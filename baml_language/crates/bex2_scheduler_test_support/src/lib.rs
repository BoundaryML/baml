//! Test-only support for driving `bex2_scheduler` from Rust: root tasks and spawned
//! tasks whose bodies are Rust functions that may suspend.
//!
//! Production tasks never keep a Rust frame on a task stack across a suspension. These
//! helpers do, so they push a sentinel [`bex2_abi::AnchorSegment`] that keeps the garbage
//! collector from walking those frames, and hand back the worker the task resumed on.
//!
//! Targets without stack switching run root tasks inline, and the
//! `task_*` suspension helpers do nothing there.

#![cfg(not(any(baml_stackless, target_family = "wasm")))]
#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::{ffi::c_void, ptr, ptr::NonNull, sync::Arc};

#[cfg(all(target_arch = "x86_64", windows))]
mod win64;
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use bex2_abi::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, OS_WORKER_ANCHOR_HEAD_OFFSET,
    OS_WORKER_RUST_DEPTH_OFFSET,
};
use bex2_abi::{OSWorker, value_layout, value_to_parts};
use bex2_heap_types::{CalleeLayout, ClosureObject, EntryPoint, ObjectLayout, Value};
use bex2_scheduler::{
    BexScheduler, BexTask, baml_rt_async_await, baml_rt_await_slow, baml_rt_sleep,
    baml_rt_spawn_closure_typed, baml_rt_yield,
};
#[cfg(all(target_arch = "x86_64", windows))]
pub use win64::rust_closure_trampoline;
#[cfg(all(target_arch = "x86_64", windows))]
use win64::{bridge_suspend, root_init_and_run_entry};

/// Body of a Rust task: runs on the task stack and returns the worker it finished on.
pub type RustTaskTrampolineFn = unsafe extern "C" fn(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker;

// ============================================================================
// Root tasks
// ============================================================================

/// Runs Rust functions as root tasks.
pub trait RustRootTask {
    /// Runs `entry` as a root task on `worker` and returns the value it stored in `out`.
    ///
    /// # Safety
    /// `worker` must belong to this scheduler's runtime, and `args_ptr` must point to
    /// `arg_count` rooted values.
    unsafe fn run_rust_root_task(
        &self,
        worker: &mut OSWorker,
        entry: RustTaskTrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
    ) -> Value;
}

impl RustRootTask for Arc<BexScheduler> {
    unsafe fn run_rust_root_task(
        &self,
        worker: &mut OSWorker,
        entry: RustTaskTrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
    ) -> Value {
        let payload = RootBootPayload {
            entry,
            args_ptr,
            arg_count,
        };
        // SAFETY: `payload` outlives the root task, which finishes before this returns.
        unsafe {
            self.run_root_task_with_init(
                worker,
                None,
                root_init_and_run_entry,
                (&raw const payload).cast::<Value>(),
                0,
            )
        }
    }
}

/// Payload passed to [`root_init_and_run_entry`] in place of the argument array.
struct RootBootPayload {
    entry: RustTaskTrampolineFn,
    args_ptr: *const Value,
    arg_count: usize,
}

unsafe extern "C" fn root_init_and_run_rust(
    worker: *mut OSWorker,
    args: *const Value,
    _arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker {
    let payload = unsafe { &*args.cast::<RootBootPayload>() };
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    let cur_worker = unsafe { (payload.entry)(worker, payload.args_ptr, payload.arg_count, out) };
    unsafe { reload_live_worker(task, cur_worker) }
}

/// Naked `TrampolineFn` adapter for [`RustRootTask::run_rust_root_task`].
///
/// Pushes a sentinel [`bex2_abi::AnchorSegment`] with
/// `stop_fp = x29, anchor_fp = 0` so Stop-The-World GC never walks through
/// un-framed Rust functions, updates `x21` to the post-migration `*mut OSWorker`
/// returned by `root_init_and_run_rust`, and pops the anchor from the live `x21`.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn root_init_and_run_entry(
    _worker: *mut c_void,
    _args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    core::arch::naked_asm!(
        "sub sp, sp, #64",
        "stp x29, x30, [sp, #0]",
        "mov x29, sp",
        // Push closed sentinel AnchorSegment at [sp, #16..#56]:
        //   prev = worker.anchor_head, stop_fp = x29,
        //   anchor_sp = 0, anchor_pc = 0, anchor_fp = x29 (== stop_fp)
        // Setting anchor_fp == stop_fp ensures both `walk_compiled_segment`
        // (0 iterations) and re-entrant `push_anchor_segment` (sees non-zero
        // anchor_fp) never walk Rust frames inside this root task.
        "ldr x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "str x9, [sp, #16]",
        "str x29, [sp, #24]",
        "stp xzr, xzr, [sp, #32]",
        "str x29, [sp, #48]",
        "add x9, sp, #16",
        "str x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "bl {rust_impl}",
        "mov x21, x0",
        // Pop sentinel AnchorSegment from live post-migration x21.
        "ldr x9, [sp, #16]",
        "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
        "ldp x29, x30, [sp, #0]",
        "add sp, sp, #64",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        rust_impl = sym root_init_and_run_rust,
    );
}

/// Naked `TrampolineFn` adapter for [`RustRootTask::run_rust_root_task`].
///
/// Pushes a sentinel [`bex2_abi::AnchorSegment`] with
/// `stop_fp = rbp, anchor_fp = 0` so Stop-The-World GC never walks through
/// un-framed Rust functions, updates `r15` to the post-migration `*mut OSWorker`
/// returned by `root_init_and_run_rust`, and pops the anchor from the live `r15`.
#[cfg(all(target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
unsafe extern "C" fn root_init_and_run_entry(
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
        // 48B frame keeps rsp 16-byte aligned; closed sentinel AnchorSegment at [rsp + 0..+40]:
        //   prev = worker.anchor_head, stop_fp = rbp,
        //   anchor_sp = 0, anchor_pc = 0, anchor_fp = rbp (== stop_fp)
        // Setting anchor_fp == stop_fp ensures both `walk_compiled_segment`
        // (0 iterations) and re-entrant `push_anchor_segment` (sees non-zero
        // anchor_fp) never walk Rust frames inside this root task.
        "sub rsp, 48",
        "mov r10, [rdi + {ANCHOR_HEAD_OFF}]",
        "mov [rsp + 0], r10",
        "mov [rsp + 8], rbp",
        "mov qword ptr [rsp + 16], 0",
        "mov qword ptr [rsp + 24], 0",
        "mov [rsp + 32], rbp",
        "mov [rdi + {ANCHOR_HEAD_OFF}], rsp",
        "call {rust_impl}",
        "mov r15, rax",
        // Pop sentinel AnchorSegment from live post-migration r15.
        "mov r10, [rsp + 0]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "add rsp, 48",
        "pop rbp",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        rust_impl = sym root_init_and_run_rust,
    );
}

/// Runs the entry inline on targets without stack switching.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
unsafe extern "C" fn root_init_and_run_entry(
    worker: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    // SAFETY: Caller guarantees `worker`, `args`, and `out` are valid.
    let _ = unsafe { root_init_and_run_rust(worker.cast::<OSWorker>(), args, arg_count, out) };
}

/// Reloads the live `*mut OSWorker` from `task.current_worker` after any call
/// that may have suspended and migrated the active [`BexTask`] to another [`OSWorker`].
#[inline]
unsafe fn reload_live_worker(task: *mut BexTask, fallback: *mut OSWorker) -> *mut OSWorker {
    if !task.is_null() {
        let cur = unsafe { (*task).current_worker.cast::<OSWorker>() };
        if !cur.is_null() {
            return cur;
        }
    }
    fallback
}

// ============================================================================
// Suspension
// ============================================================================

/// Calls the suspending runtime function `stub(a, b, c)` with `worker` in the pinned worker
/// register, stores its two-word result in `out` unless `out` is null, and returns the
/// worker the task resumed on. A sentinel `AnchorSegment` covers the Rust frames below.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn bridge_suspend(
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

#[cfg(all(target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
unsafe extern "C" fn bridge_suspend(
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

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
unsafe fn bridge_suspend(
    worker: *mut OSWorker,
    _a: u64,
    _b: u64,
    _c: u64,
    _out: *mut Value,
    _stub: *const (),
) -> *mut OSWorker {
    worker
}

/// Calls the parking stub `stub`, which takes at most three arguments, and returns the
/// worker the task resumed on and the result.
pub unsafe fn task_call_stub(
    worker: *mut OSWorker,
    stub: *const (),
    [a, b, c]: [u64; 3],
) -> (*mut OSWorker, Value) {
    let mut res = Value::NULL;
    // SAFETY: Caller guarantees `worker` runs the current task.
    let worker = unsafe { bridge_suspend(worker, a, b, c, &raw mut res, stub) };
    (worker, res)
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

/// Suspends the task for `delay_ns` and returns the worker it resumed on.
pub unsafe fn task_sleep_ns(worker: *mut OSWorker, delay_ns: i64, shielded: bool) -> *mut OSWorker {
    let (hdr, pay) = value_to_parts(Value::int(delay_ns));
    let stub = baml_rt_sleep as *const ();
    // SAFETY: Caller guarantees `worker` runs the current task.
    unsafe { bridge_suspend(worker, hdr, pay, u64::from(shielded), ptr::null_mut(), stub) }
}

/// Yields to the scheduler and returns the worker the task resumed on.
pub unsafe fn task_yield(worker: *mut OSWorker) -> *mut OSWorker {
    let stub = baml_rt_yield as *const ();
    // SAFETY: Caller guarantees `worker` runs the current task.
    unsafe { bridge_suspend(worker, 0, 0, 0, ptr::null_mut(), stub) }
}

/// Awaits the `NativeAsyncOp` at `op_ptr` and returns the worker the task resumed on and
/// the operation's result.
pub unsafe fn task_async_await(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
    shielded: bool,
) -> (*mut OSWorker, Value) {
    let mut res = Value::NULL;
    let stub = baml_rt_async_await as *const ();
    // SAFETY: Caller guarantees `worker` runs the current task.
    let worker = unsafe {
        bridge_suspend(
            worker,
            op_ptr as u64,
            u64::from(shielded),
            0,
            &raw mut res,
            stub,
        )
    };
    (worker, res)
}

// ============================================================================
// Spawning
// ============================================================================

/// Spawns `body` as compiled `spawn` does, without a `Future` type argument.
pub unsafe fn task_spawn_simple(worker: *mut OSWorker, body: Value) -> (*mut OSWorker, Value) {
    let mut future = Value::NULL;
    let (hdr, pay) = value_to_parts(body);
    let (ty_hdr, ty_pay) = value_to_parts(Value::NULL);
    // SAFETY: Caller guarantees `worker` is valid and anchored.
    unsafe { baml_rt_spawn_closure_typed(worker, hdr, pay, ty_hdr, ty_pay, &raw mut future) };
    (worker, future)
}

/// Allocates a migration-safe `ClosureObject` backed by `target` (stored as an
/// `int` in `captures[0]`) followed by user `captures` in `captures[1..]`.
pub fn alloc_rust_task_closure(
    worker: &mut OSWorker,
    target: RustTaskTrampolineFn,
    captures: &[Value],
) -> Value {
    let mut all_caps = Vec::with_capacity(1 + captures.len());
    all_caps.push(Value::int(target as usize as i64));
    all_caps.extend_from_slice(captures);
    // SAFETY: `rust_closure_trampoline` is a valid function pointer.
    let entry = unsafe {
        EntryPoint::from_ptr(
            NonNull::new(rust_closure_trampoline as *const () as *mut u8)
                .expect("non-null trampoline fn ptr"),
        )
    };
    // SAFETY: `all_caps` contains valid `Value`s rooted in the newly allocated closure.
    unsafe { worker.alloc_closure_from_values(entry, None, CalleeLayout::EMPTY, &[], &all_caps) }
}

/// Wraps a [`RustTaskTrampolineFn`] for both compiled-BAML callers (via
/// `lower_indirect_call`) and spawned-task roots (via `baml_rt_task_boot_trampoline`).
///
/// Protocol (matching `baml_cranelift`'s `push_anchor_segment` / `pop_anchor_segment`
/// and `build_anchor_stub`'s `rust_depth` tracking):
/// 1. Standard frame prologue (`[fp + 0] = caller_fp`, `[fp + 8] = caller_pc`,
///    `fp + 16 = caller_sp`) so compiled-caller capture matches `build_anchor_stub`.
/// 2. If `prev_head = worker.header.anchor_head` is non-null (i.e. invoked from
///    compiled BAML or nested under an existing anchor, NOT as a spawned-task root):
///    - Increments `worker.ext.rust_depth` by `1` (`NB-93`/`NB-94`) so parking or
///      preempting across the Rust closure frame immediately hard-traps / is blocked.
///    - If `prev_head.anchor_fp == 0`, populates `prev_head.{anchor_sp, anchor_pc,
///      anchor_fp}` with our compiled caller's frame so STW GC walks the compiled
///      caller if the Rust closure allocates.
///
///    When `prev_head == null` (a spawned-task root booted directly via
///    `baml_rt_task_boot_trampoline`, analogous to `root_init_and_run_entry`),
///    `rust_depth` is left untouched so migration-safe Rust task drivers in tests
///    can intentionally call `task_yield` / `task_sleep_ns` / `task_await_future`.
/// 3. Pushes a closed sentinel [`bex2_abi::AnchorSegment`] with `stop_fp = fp` and
///    `anchor_fp = fp` (`== stop_fp`, non-zero) so:
///    - `walk_compiled_segment` skips our Rust frames in 0 iterations (`fp == stop_fp`), and
///    - any re-entrant compiled BAML callback invoked from inside the Rust closure sees
///      `prev_head.anchor_fp != 0` and does NOT overwrite our sentinel with Rust frames.
/// 4. On return from `dispatch_rust_closure_trampoline`, pops the sentinel from the live
///    post-migration `*mut OSWorker`, restores `worker.ext.rust_depth` if `prev_head != 0`,
///    clears `prev_head`'s anchor fields if step 2 wrote them, and updates the pinned worker
///    register (`x21` / `r15`) iff entered with `pinned == entry_worker` (preserving
///    callee-saved `x21` / `r15` for external callers).
///
/// The `ClosureObject`'s `captures[0]` stores a `CellObject` holding the [`RustTaskTrampolineFn`]
/// address as `Value::int(fn_ptr as i64)`, and `captures[1..]` hold user capture cells.
#[cfg(target_arch = "aarch64")]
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
        // Standard AAPCS64/Cranelift frame prologue:
        //   [x29 + 0] = caller_fp, [x29 + 8] = caller_pc, x29 + 16 = caller_sp
        "stp x29, x30, [sp, #-16]!",
        "mov x29, sp",
        // Local stack (64B, 16B aligned):
        //   [sp, #0..#40] = sentinel AnchorSegment S1
        //   [sp, #40]     = wrote_prev (u32: 0 or 1)
        //   [sp, #44]     = prev_rust_depth (u32, valid iff prev_head != 0)
        //   [sp, #48]     = entry_x21
        //   [sp, #56]     = entry_worker (x0)
        "sub sp, sp, #64",
        "stp x21, x0, [sp, #48]",
        "ldr x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "mov w10, wzr",
        // If prev_head != 0: bump worker.ext.rust_depth by 1 (`NB-93`/`NB-94`);
        // if prev_head.anchor_fp == 0, also record compiled caller frame.
        "cbz x9, 1f",
        "ldr w11, [x0, #{RUST_DEPTH_OFF}]",
        "str w11, [sp, #44]",
        "add w11, w11, #1",
        "str w11, [x0, #{RUST_DEPTH_OFF}]",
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
        // Push closed sentinel AnchorSegment S1 (anchor_fp = stop_fp = x29).
        "str x9,  [sp, #{SEG_PREV_OFF}]",
        "str x29, [sp, #{SEG_STOP_FP_OFF}]",
        "str xzr, [sp, #{SEG_SP_OFF}]",
        "str xzr, [sp, #{SEG_PC_OFF}]",
        "str x29, [sp, #{SEG_FP_OFF}]",
        "mov x9, sp",
        "str x9, [x0, #{ANCHOR_HEAD_OFF}]",
        // Dispatch to Rust closure (returns live post-migration *mut OSWorker in x0).
        "bl {dispatch}",
        // Pop sentinel from live post-migration worker (x0).
        "ldr x9,  [sp, #{SEG_PREV_OFF}]",
        "str x9,  [x0, #{ANCHOR_HEAD_OFF}]",
        // If prev_head != 0, restore rust_depth and clear prev_head if we wrote it.
        "cbz x9, 2f",
        "ldr w11, [sp, #44]",
        "str w11, [x0, #{RUST_DEPTH_OFF}]",
        "ldr w10, [sp, #40]",
        "cbz w10, 2f",
        "str xzr, [x9, #{SEG_SP_OFF}]",
        "str xzr, [x9, #{SEG_PC_OFF}]",
        "str xzr, [x9, #{SEG_FP_OFF}]",
        "2:",
        // Update pinned x21 iff entered with x21 == entry_worker; else restore entry_x21.
        "ldp x11, x12, [sp, #48]",
        "cmp x11, x12",
        "csel x21, x0, x11, eq",
        "add sp, sp, #64",
        "ldp x29, x30, [sp], #16",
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

#[cfg(all(target_arch = "x86_64", not(windows)))]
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
        // Standard System V / Cranelift frame prologue:
        //   [rbp + 0] = caller_fp, [rbp + 8] = caller_pc, rbp + 16 = caller_sp
        "push rbp",
        "mov rbp, rsp",
        // Local stack (64B, preserves 16B alignment):
        //   [rsp + 0..40] = sentinel AnchorSegment S1
        //   [rsp + 40]    = wrote_prev (u32: 0 or 1)
        //   [rsp + 44]    = prev_rust_depth (u32, valid iff prev_head != 0)
        //   [rsp + 48]    = entry_r15
        //   [rsp + 56]    = entry_worker (rdi)
        "sub rsp, 64",
        "mov [rsp + 48], r15",
        "mov [rsp + 56], rdi",
        "mov rax, [rdi + {ANCHOR_HEAD_OFF}]",
        "xor r10d, r10d",
        // If prev_head != 0: bump worker.ext.rust_depth by 1 (`NB-93`/`NB-94`);
        // if prev_head.anchor_fp == 0, also record compiled caller frame.
        "test rax, rax",
        "jz 2f",
        "mov r11d, dword ptr [rdi + {RUST_DEPTH_OFF}]",
        "mov dword ptr [rsp + 44], r11d",
        "add r11d, 1",
        "mov dword ptr [rdi + {RUST_DEPTH_OFF}], r11d",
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
        // Push closed sentinel AnchorSegment S1 (anchor_fp = stop_fp = rbp).
        "mov [rsp + {SEG_PREV_OFF}], rax",
        "mov [rsp + {SEG_STOP_FP_OFF}], rbp",
        "mov qword ptr [rsp + {SEG_SP_OFF}], 0",
        "mov qword ptr [rsp + {SEG_PC_OFF}], 0",
        "mov [rsp + {SEG_FP_OFF}], rbp",
        "mov [rdi + {ANCHOR_HEAD_OFF}], rsp",
        // Dispatch to Rust closure (returns live post-migration *mut OSWorker in rax).
        "call {dispatch}",
        // Pop sentinel from live post-migration worker (rax).
        "mov r10, [rsp + {SEG_PREV_OFF}]",
        "mov [rax + {ANCHOR_HEAD_OFF}], r10",
        // If prev_head != 0, restore rust_depth and clear prev_head if we wrote it.
        "test r10, r10",
        "jz 3f",
        "mov r11d, dword ptr [rsp + 44]",
        "mov dword ptr [rax + {RUST_DEPTH_OFF}], r11d",
        "cmp dword ptr [rsp + 40], 0",
        "je 3f",
        "mov qword ptr [r10 + {SEG_SP_OFF}], 0",
        "mov qword ptr [r10 + {SEG_PC_OFF}], 0",
        "mov qword ptr [r10 + {SEG_FP_OFF}], 0",
        "3:",
        // Update pinned r15 iff entered with r15 == entry_worker; else restore entry_r15.
        "mov r11, [rsp + 48]",
        "cmp r11, [rsp + 56]",
        "cmove r11, rax",
        "mov r15, r11",
        "add rsp, 64",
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

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub unsafe extern "C" fn rust_closure_trampoline(
    worker: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    // SAFETY: Caller guarantees `worker`, `args`, and `out` are valid.
    let w = worker.cast::<OSWorker>();
    let bumped = !unsafe { (&*w).header.anchor_head }.is_null();
    let prev_depth = if bumped {
        let prev = unsafe { (&*w).ext.rust_depth };
        unsafe { (&mut *w).ext.rust_depth = prev.wrapping_add(1) };
        prev
    } else {
        0
    };
    let post = unsafe { dispatch_rust_closure_trampoline(w, args, arg_count, out) };
    if bumped {
        unsafe { (&mut *post).ext.rust_depth = prev_depth };
    }
}

/// Dispatches a `ClosureObject` whose `captures[0]` stores a `CellObject` holding
/// a [`RustTaskTrampolineFn`] as `Value::int(fn_ptr as i64)`.
unsafe extern "C" fn dispatch_rust_closure_trampoline(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker {
    if arg_count == 0 || args.is_null() {
        return worker;
    }
    let closure_val = unsafe { *args };
    if unsafe { value_layout(closure_val) } != Some(ObjectLayout::Closure) {
        return worker;
    }
    let Some(obj) = closure_val.as_ptr() else {
        return worker;
    };
    let clo = unsafe { obj.cast::<ClosureObject>().as_ref() };
    let captures = clo.captures();
    if captures.is_empty() {
        return worker;
    }
    let cell_ptr = unsafe { captures[0].cell };
    let Some(fn_addr) = unsafe { cell_ptr.as_ref() }.value.get_relaxed().as_int() else {
        return worker;
    };
    if fn_addr == 0 {
        return worker;
    }
    #[allow(clippy::cast_possible_truncation)]
    let target: RustTaskTrampolineFn = unsafe { std::mem::transmute(fn_addr as usize) };
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    let post = unsafe { target(worker, args, arg_count, out) };
    unsafe { reload_live_worker(task, post) }
}
