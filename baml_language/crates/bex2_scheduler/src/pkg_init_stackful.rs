//! Stackful-only package initialization slow paths, naked worker-register
//! bridges (`aarch64` / `x86_64` `SysV`), and Rust-task closure trampolines.
//!
//! Compiled only when `not(stackless)`; included as `pkg_init::stackful`.

use std::{ffi::c_void, ptr::NonNull, sync::atomic::Ordering};

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_abi::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, OS_WORKER_ANCHOR_HEAD_OFFSET,
    OS_WORKER_RUST_DEPTH_OFFSET, value_to_parts,
};
use bex2_abi::{OSWorker, OSWorkerHeader, ProgramInitFn, RtPanic, value_layout};
use bex2_heap_types::{CalleeLayout, ClosureObject, EntryPoint, ObjectLayout, Value};

use crate::{
    pkg_init::{
        DynamicPackageDesc, PKG_INIT_ERROR, PKG_INIT_RUN, PKG_INIT_SKIP, PKG_INIT_WAIT,
        PackageInitState, PackageInitTable, RustTaskTrampolineFn, baml_rt_pkg_init_begin,
        baml_rt_pkg_init_end, is_same_init_owner,
    },
    scheduler::Scheduler,
    task::{BexTask, BexTaskRef},
};

impl PackageInitTable {
    /// Tier-1 slow-path implementation for [`baml_rt_program_init_once`].
    /// Returns the live (possibly post-migration) `*mut OSWorker`.
    unsafe fn run_program_init_once_slow(
        &self,
        mut worker: *mut OSWorker,
        scheduler: &Scheduler,
        init_fn: ProgramInitFn,
    ) -> *mut OSWorker {
        enum StaticBegin {
            Done,
            Run,
            Wait(Value),
            CycleError,
            Failed(Value, Value),
            NeedAlloc,
        }

        let current_task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
        let current_ref = unsafe { BexTaskRef::from_raw(current_task) };
        let current_thread = std::thread::current().id();
        let mut prealloc_future: Option<Value> = None;

        loop {
            let action = {
                let mut guard = self.state.lock().unwrap();
                match guard.static_state {
                    PackageInitState::Done => StaticBegin::Done,
                    PackageInitState::Uninit => {
                        if let Some(future_val) = prealloc_future.take() {
                            guard.static_state = PackageInitState::Initializing {
                                owner_task: current_ref,
                                owner_thread: current_thread,
                                has_own_init: true,
                                future: future_val,
                            };
                            StaticBegin::Run
                        } else {
                            StaticBegin::NeedAlloc
                        }
                    }
                    PackageInitState::Initializing {
                        owner_task,
                        owner_thread,
                        future,
                        ..
                    } => {
                        if is_same_init_owner(owner_task, owner_thread, current_ref) {
                            StaticBegin::CycleError
                        } else {
                            StaticBegin::Wait(future)
                        }
                    }
                    PackageInitState::Failed { error, context } => {
                        StaticBegin::Failed(error, context)
                    }
                }
            };

            match action {
                StaticBegin::Done => return worker,
                StaticBegin::NeedAlloc => {
                    // Allocate FutureObject OUTSIDE `self.state` mutex!
                    let future_val = unsafe { (&mut *worker).alloc_future_val(0) };
                    prealloc_future = Some(future_val);
                }
                StaticBegin::CycleError => {
                    unsafe {
                        (&mut *worker).throw_panic(RtPanic::UserPanic(
                            "cyclic static program initialization",
                        ));
                    }
                    return worker;
                }
                StaticBegin::Failed(error, context) => {
                    unsafe {
                        (&mut *worker).rethrow_exception(error, context);
                    }
                    return worker;
                }
                StaticBegin::Wait(wait_future) => {
                    if !current_task.is_null() {
                        let (new_worker, _res) =
                            unsafe { task_await_future(worker, wait_future, false) };
                        worker = unsafe { reload_live_worker(current_task, new_worker) };
                    } else {
                        // Raw non-task fallback: poll safepoint until static init finishes.
                        unsafe { self.wait_static_outside_task(worker) };
                    }
                    return worker;
                }
                StaticBegin::Run => {
                    // We exclusively own static initialization for this Runtime.
                    worker = unsafe { call_program_init_in_task(worker, init_fn) };
                    worker = unsafe { reload_live_worker(current_task, worker) };

                    let worker_ref = unsafe { &*worker };
                    let has_exc = worker_ref.ext.has_exception != 0;
                    let error = worker_ref.ext.thrown_value;
                    let context = worker_ref.ext.thrown_context;

                    unsafe {
                        self.complete_static_init_for_root(scheduler, has_exc, error, context);
                    }
                    return worker;
                }
            }
        }
    }

    /// Fallback wait loop when a non-`BexTask` raw thread races with static init.
    pub(super) unsafe fn wait_static_outside_task(&self, worker: *mut OSWorker) {
        let worker_ref = unsafe { &mut *worker };
        loop {
            worker_ref.poll_safepoint();
            let outcome = {
                let guard = self.state.lock().unwrap();
                match guard.static_state {
                    PackageInitState::Done => Some(None),
                    PackageInitState::Failed { error, context } => Some(Some((error, context))),
                    PackageInitState::Initializing { .. } | PackageInitState::Uninit => None,
                }
            };
            match outcome {
                Some(None) => return,
                Some(Some((error, context))) => {
                    worker_ref.rethrow_exception(error, context);
                    return;
                }
                None => std::thread::yield_now(),
            }
        }
    }

    /// Fallback wait loop when a non-`BexTask` raw thread races with dynamic package init.
    unsafe fn wait_dynamic_outside_task(&self, worker: *mut OSWorker, pkg_id: u32) {
        let static_count = self.static_pkg_count.load(Ordering::Acquire);
        if pkg_id < static_count {
            unsafe { self.wait_static_outside_task(worker) };
            return;
        }
        let dyn_idx = (pkg_id - static_count) as usize;
        let worker_ref = unsafe { &mut *worker };
        loop {
            worker_ref.poll_safepoint();
            let outcome = {
                let guard = self.state.lock().unwrap();
                match guard.dynamic_entries.get(dyn_idx).map(|s| s.state) {
                    Some(PackageInitState::Done) | None => Some(None),
                    Some(PackageInitState::Failed { error, context }) => {
                        Some(Some((error, context)))
                    }
                    Some(PackageInitState::Initializing { .. } | PackageInitState::Uninit) => None,
                }
            };
            match outcome {
                Some(None) => return,
                Some(Some((error, context))) => {
                    worker_ref.rethrow_exception(error, context);
                    return;
                }
                None => std::thread::yield_now(),
            }
        }
    }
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

/// Rust implementation backing [`baml_rt_program_init_once`], returning the live
/// (possibly post-migration) `*mut OSWorkerHeader` so the `aarch64` naked wrapper
/// updates the pinned `x21` register.
unsafe extern "C" fn baml_rt_program_init_once_rust(
    worker: *mut OSWorkerHeader,
    init_fn: Option<ProgramInitFn>,
) -> *mut OSWorkerHeader {
    if worker.is_null() {
        return worker;
    }
    let Some(init) = init_fn else {
        return worker;
    };
    let worker_ptr = worker.cast::<OSWorker>();
    let worker_ref = unsafe { &*worker_ptr };
    let Some(scheduler) = Scheduler::from_worker(worker_ref) else {
        unsafe { init(worker_ptr.cast::<c_void>()) };
        return worker;
    };

    // Fast path: 1 Acquire atomic load, zero locks!
    if scheduler.pkg_init.is_static_init_done() {
        return worker;
    }

    let live = unsafe {
        scheduler
            .pkg_init
            .run_program_init_once_slow(worker_ptr, scheduler, init)
    };
    live.cast::<OSWorkerHeader>()
}

/// Tier-1 per-[`bex2_abi::Runtime`] once-guard for static `baml_program_init`.
///
/// - Fast path: `static_init_done.load(Acquire) == true` returns immediately with
///   **zero locks**.
/// - Slow path: guarantees `init_fn` runs at most once per [`bex2_abi::Runtime`];
///   concurrent [`BexTask`]s await the static init [`bex2_heap_types::FutureObject`]
///   without blocking their [`OSWorker`]; failures are recorded as `Failed` (GC-rooted)
///   and propagated to waiters and subsequent callers.
/// - On `aarch64` (`x21`) and `x86_64` `SysV` (`r15`), wrapped in a naked shim that
///   updates the pinned `*mut OSWorker` register from the returned live post-migration
///   worker so compiled callers never observe a stale pre-migration worker register.
#[cfg(target_arch = "aarch64")]
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
#[unsafe(naked)]
pub unsafe extern "C" fn baml_rt_program_init_once(
    _worker: *mut OSWorkerHeader,
    _init_fn: Option<ProgramInitFn>,
) {
    core::arch::naked_asm!(
        "stp x29, x30, [sp, #-16]!",
        "mov x29, sp",
        "bl {rust_impl}",
        "cbz x0, 1f",
        "mov x21, x0",
        "1:",
        "ldp x29, x30, [sp], #16",
        "ret",
        rust_impl = sym baml_rt_program_init_once_rust,
    );
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
#[unsafe(naked)]
pub unsafe extern "C" fn baml_rt_program_init_once(
    _worker: *mut OSWorkerHeader,
    _init_fn: Option<ProgramInitFn>,
) {
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "call {rust_impl}",
        "test rax, rax",
        "jz 2f",
        "mov r15, rax",
        "2:",
        "pop rbp",
        "ret",
        rust_impl = sym baml_rt_program_init_once_rust,
    );
}

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_program_init_once(
    worker: *mut OSWorkerHeader,
    init_fn: Option<ProgramInitFn>,
) {
    // SAFETY: Caller guarantees `worker` and `init_fn` are valid.
    let _ = unsafe { baml_rt_program_init_once_rust(worker, init_fn) };
}

/// Recursively ensures `pkg_id` and all its transitive dependencies are initialized
/// on the active [`BexTask`], returning the live (possibly migrated) `*mut OSWorker`.
///
/// - Any package with `pkg_id < static_pkg_count` and `static_init_done == true`
///   short-circuits immediately with **zero locks** and without calling `resolve`.
/// - Dynamic packages (`pkg_id >= static_pkg_count`) run the full
///   `baml_rt_pkg_init_begin` / `await` / dependency-recursion / `init_fn` /
///   `baml_rt_pkg_init_end` protocol.
/// - On failure or real `InitCycle`, transitions every active owning package on the
///   call stack to `Failed`, wakes all waiting [`BexTask`]s with the error, and
///   returns with `(*worker).has_exception() == true`.
pub unsafe fn ensure_package_initialized<'a, F>(
    mut worker: *mut OSWorker,
    pkg_id: u32,
    resolve: &F,
) -> *mut OSWorker
where
    F: Fn(u32) -> DynamicPackageDesc<'a>,
{
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };

    // Tier-1 static package check BEFORE calling `resolve` so dynamic loaders never
    // need to provide descriptors for statically compiled packages `0..static_pkg_count`.
    let static_count = Scheduler::from_worker(unsafe { &*worker })
        .map_or(0, |scheduler| scheduler.pkg_init.static_pkg_count());
    if pkg_id < static_count {
        if let Some(scheduler) = Scheduler::from_worker(unsafe { &*worker })
            && scheduler.pkg_init.is_static_init_done()
        {
            return worker;
        }
        let mut wait_future = Value::NULL;
        let status = unsafe {
            baml_rt_pkg_init_begin(
                worker.cast::<OSWorkerHeader>(),
                pkg_id,
                0,
                &raw mut wait_future,
            )
        };
        if status == PKG_INIT_WAIT {
            if !task.is_null() {
                let (new_worker, _res) = unsafe { task_await_future(worker, wait_future, false) };
                worker = unsafe { reload_live_worker(task, new_worker) };
            } else if let Some(scheduler) = Scheduler::from_worker(unsafe { &*worker }) {
                unsafe { scheduler.pkg_init.wait_static_outside_task(worker) };
            }
        }
        return worker;
    }

    let desc = resolve(pkg_id);
    let mut wait_future = Value::NULL;
    let status = unsafe {
        baml_rt_pkg_init_begin(
            worker.cast::<OSWorkerHeader>(),
            desc.pkg_id,
            u8::from(desc.has_own_init),
            &raw mut wait_future,
        )
    };

    match status {
        PKG_INIT_SKIP | PKG_INIT_ERROR => worker,
        PKG_INIT_WAIT => {
            if !task.is_null() {
                let (new_worker, _res) = unsafe { task_await_future(worker, wait_future, false) };
                worker = unsafe { reload_live_worker(task, new_worker) };
            } else if let Some(scheduler) = Scheduler::from_worker(unsafe { &*worker }) {
                unsafe {
                    scheduler
                        .pkg_init
                        .wait_dynamic_outside_task(worker, desc.pkg_id);
                }
            }
            worker
        }
        PKG_INIT_RUN => {
            // 1. Initialize every dependency first (0-cost short-circuit for static deps).
            for &dep_id in desc.dependencies {
                if let Some(scheduler) = Scheduler::from_worker(unsafe { &*worker })
                    && dep_id < scheduler.pkg_init.static_pkg_count()
                    && scheduler.pkg_init.is_static_init_done()
                {
                    continue;
                }
                worker = unsafe { ensure_package_initialized(worker, dep_id, resolve) };
                worker = unsafe { reload_live_worker(task, worker) };
                if unsafe { (*worker).has_exception() } {
                    unsafe {
                        baml_rt_pkg_init_end(worker.cast::<OSWorkerHeader>(), desc.pkg_id);
                    }
                    return worker;
                }
            }

            // 2. Run this package's own `$init` body (if any).
            if let Some(init_fn) = desc.init_fn {
                worker = unsafe { call_program_init_in_task(worker, init_fn) };
                worker = unsafe { reload_live_worker(task, worker) };
            }

            // 3. Transition `Initializing -> Done | Failed` and wake all waiters.
            unsafe {
                baml_rt_pkg_init_end(worker.cast::<OSWorkerHeader>(), desc.pkg_id);
            }
            worker
        }
        other => unreachable!("unexpected baml_rt_pkg_init_begin status {other}"),
    }
}

// ============================================================================
// Root Boot Payload & Migration-Safe BexTask Suspension / Call Bridges
// ============================================================================

/// Stack-local payload passed into [`root_init_and_run_entry`] by
/// [`Scheduler::run_rust_root_task`].
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
pub(crate) struct RootBootPayload {
    pub(crate) entry: RustTaskTrampolineFn,
    pub(crate) args_ptr: *const Value,
    pub(crate) arg_count: usize,
}

#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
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

#[cfg(target_arch = "aarch64")]
mod aarch64_bridges {
    use core::arch::naked_asm;
    use std::ffi::c_void;

    use bex2_abi::{OS_WORKER_ANCHOR_HEAD_OFFSET, OSWorker, OSWorkerHeader, ProgramInitFn};
    use bex2_heap_types::Value;

    use super::{baml_rt_program_init_once, root_init_and_run_rust};
    use crate::switch::{baml_rt_await_slow, baml_rt_io_wait, baml_rt_sleep, baml_rt_yield};

    /// Pure-assembly `TrampolineFn` tail-calling a `ProgramInitFn(worker)` passed
    /// in `args` (`x1`) with **ZERO** Rust frames on `BexTaskStack`.
    #[unsafe(naked)]
    pub(crate) unsafe extern "C" fn program_init_trampoline(
        _worker: *mut c_void,
        _init_fn_as_args: *const Value,
        _arg_count: usize,
        _out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
        naked_asm!("br x1");
    }

    /// Naked `TrampolineFn` adapter for [`Scheduler::run_rust_root_task`].
    ///
    /// Pushes a sentinel [`bex2_abi::AnchorSegment`] with
    /// `stop_fp = x29, anchor_fp = 0` so Stop-The-World GC never walks through
    /// un-framed Rust functions, updates `x21` to the post-migration `*mut OSWorker`
    /// returned by `root_init_and_run_rust`, and pops the anchor from the live `x21`.
    #[unsafe(naked)]
    pub(crate) unsafe extern "C" fn root_init_and_run_entry(
        _worker: *mut c_void,
        _args: *const Value,
        _arg_count: usize,
        _out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
        naked_asm!(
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

    /// Invokes [`baml_rt_program_init_once`] with `x21 = worker` while preserving
    /// the Rust caller's callee-saved `x21`, returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_program_init_once(
        _worker: *mut OSWorkerHeader,
        _init_fn: Option<ProgramInitFn>,
    ) -> *mut OSWorker {
        naked_asm!(
            "sub sp, sp, #32",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x21, x0",
            "bl {init_once}",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #32",
            "ret",
            init_once = sym baml_rt_program_init_once,
        );
    }

    /// Invokes `baml_rt_await_slow` with `x21 = worker` and a sentinel
    /// `AnchorSegment` (`stop_fp = x29`) so suspended-task GC never walks Rust
    /// frames below this bridge, writes the result `Value` into `*out_res`, and
    /// returns the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_await_slow(
        _worker: *mut OSWorker,
        _future_hdr: u64,
        _future_pay: u64,
        _shielded: usize,
        _out_res: *mut Value,
    ) -> *mut OSWorker {
        naked_asm!(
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
            "bl {await_slow}",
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
            await_slow = sym baml_rt_await_slow,
        );
    }

    /// Invokes `baml_rt_sleep` with `x21 = worker` and sentinel `AnchorSegment`,
    /// returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_sleep(
        _worker: *mut OSWorker,
        _delay_hdr: u64,
        _delay_pay: u64,
        _shielded: usize,
    ) -> *mut OSWorker {
        naked_asm!(
            "sub sp, sp, #80",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x21, x0",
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
            "bl {sleep_fn}",
            "ldr x9, [sp, #32]",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #80",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            sleep_fn = sym baml_rt_sleep,
        );
    }

    /// Invokes `baml_rt_yield` with `x21 = worker` and sentinel `AnchorSegment`,
    /// returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_yield(_worker: *mut OSWorker) -> *mut OSWorker {
        naked_asm!(
            "sub sp, sp, #80",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x21, x0",
            "ldr x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "str x9, [sp, #32]",
            "str x29, [sp, #40]",
            "stp xzr, xzr, [sp, #48]",
            "str xzr, [sp, #64]",
            "add x9, sp, #32",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "bl {yield_fn}",
            "ldr x9, [sp, #32]",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #80",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            yield_fn = sym baml_rt_yield,
        );
    }

    /// Invokes `baml_rt_io_wait(op_ptr, shielded_flag)` with `x21 = worker` and
    /// sentinel `AnchorSegment`, returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_io_wait(
        _worker: *mut OSWorker,
        _op_ptr: usize,
        _shielded_flag: usize,
    ) -> *mut OSWorker {
        naked_asm!(
            "sub sp, sp, #80",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x21, x0",
            "ldr x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "str x9, [sp, #32]",
            "str x29, [sp, #40]",
            "stp xzr, xzr, [sp, #48]",
            "str xzr, [sp, #64]",
            "add x9, sp, #32",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x1",
            "mov x1, x2",
            "bl {io_wait_fn}",
            "ldr x9, [sp, #32]",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #80",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            io_wait_fn = sym baml_rt_io_wait,
        );
    }

    /// Calls a `ProgramInitFn(worker)` with `x21 = worker` (so compiled
    /// `baml_program_init` preserves migrated `x21`) and returns the post-call `x21`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_call_program_init(
        _worker: *mut OSWorker,
        _init_fn: ProgramInitFn,
    ) -> *mut OSWorker {
        naked_asm!(
            "sub sp, sp, #32",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x21, x0",
            "blr x1",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #32",
            "ret",
        );
    }
}

#[cfg(target_arch = "aarch64")]
pub(crate) use aarch64_bridges::{program_init_trampoline, root_init_and_run_entry};

#[cfg(all(target_arch = "x86_64", not(windows)))]
mod x86_64_sysv_bridges {
    use core::arch::naked_asm;
    use std::ffi::c_void;

    use bex2_abi::{OS_WORKER_ANCHOR_HEAD_OFFSET, OSWorker, OSWorkerHeader, ProgramInitFn};
    use bex2_heap_types::Value;

    use super::{baml_rt_program_init_once, root_init_and_run_rust};
    use crate::switch::{baml_rt_await_slow, baml_rt_io_wait, baml_rt_sleep, baml_rt_yield};

    /// Pure-assembly `TrampolineFn` tail-calling a `ProgramInitFn(worker)` passed
    /// in `args` (`rsi`) with **ZERO** Rust frames on `BexTaskStack`.
    #[unsafe(naked)]
    pub(crate) unsafe extern "C" fn program_init_trampoline(
        _worker: *mut c_void,
        _init_fn_as_args: *const Value,
        _argc: usize,
        _out: *mut Value,
        _type_args: *const Value,
        _ntypeargs: usize,
    ) {
        naked_asm!("jmp rsi");
    }

    /// Naked `TrampolineFn` adapter for [`Scheduler::run_rust_root_task`].
    ///
    /// Pushes a sentinel [`bex2_abi::AnchorSegment`] with
    /// `stop_fp = rbp, anchor_fp = 0` so Stop-The-World GC never walks through
    /// un-framed Rust functions, updates `r15` to the post-migration `*mut OSWorker`
    /// returned by `root_init_and_run_rust`, and pops the anchor from the live `r15`.
    #[unsafe(naked)]
    pub(crate) unsafe extern "C" fn root_init_and_run_entry(
        _worker: *mut c_void,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
        _type_args: *const Value,
        _ntypeargs: usize,
    ) {
        naked_asm!(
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

    /// Invokes [`baml_rt_program_init_once`] with `r15 = worker` while preserving
    /// the Rust caller's callee-saved `r15`, returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_program_init_once(
        _worker: *mut OSWorkerHeader,
        _init_fn: Option<ProgramInitFn>,
    ) -> *mut OSWorker {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push r15",
            "sub rsp, 8",
            "mov r15, rdi",
            "call {init_once}",
            "mov rax, r15",
            "add rsp, 8",
            "pop r15",
            "pop rbp",
            "ret",
            init_once = sym baml_rt_program_init_once,
        );
    }

    /// Invokes `baml_rt_await_slow` with `r15 = worker` and a sentinel
    /// `AnchorSegment` (`stop_fp = rbp`) so suspended-task GC never walks Rust
    /// frames below this bridge, writes the result `Value` into `*out_res`, and
    /// returns the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_await_slow(
        _worker: *mut OSWorker,
        _future_hdr: u64,
        _future_pay: u64,
        _shielded: usize,
        _out_res: *mut Value,
    ) -> *mut OSWorker {
        naked_asm!(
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
            "call {await_slow}",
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
            await_slow = sym baml_rt_await_slow,
        );
    }

    /// Invokes `baml_rt_sleep` with `r15 = worker` and sentinel `AnchorSegment`,
    /// returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_sleep(
        _worker: *mut OSWorker,
        _delay_hdr: u64,
        _delay_pay: u64,
        _shielded: usize,
    ) -> *mut OSWorker {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "sub rsp, 48",
            "mov r15, rdi",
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
            "call {sleep_fn}",
            "mov r10, [rsp + 0]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rax, r15",
            "add rsp, 48",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            sleep_fn = sym baml_rt_sleep,
        );
    }

    /// Invokes `baml_rt_yield` with `r15 = worker` and sentinel `AnchorSegment`,
    /// returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_yield(_worker: *mut OSWorker) -> *mut OSWorker {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "sub rsp, 48",
            "mov r15, rdi",
            "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
            "mov [rsp + 0], r10",
            "mov [rsp + 8], rbp",
            "mov qword ptr [rsp + 16], 0",
            "mov qword ptr [rsp + 24], 0",
            "mov qword ptr [rsp + 32], 0",
            "mov [r15 + {ANCHOR_HEAD_OFF}], rsp",
            "call {yield_fn}",
            "mov r10, [rsp + 0]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rax, r15",
            "add rsp, 48",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            yield_fn = sym baml_rt_yield,
        );
    }

    /// Invokes `baml_rt_io_wait(op_ptr, shielded_flag)` with `r15 = worker` and
    /// sentinel `AnchorSegment`, returning the post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_io_wait(
        _worker: *mut OSWorker,
        _op_ptr: usize,
        _shielded_flag: usize,
    ) -> *mut OSWorker {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "sub rsp, 48",
            "mov r15, rdi",
            "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
            "mov [rsp + 0], r10",
            "mov [rsp + 8], rbp",
            "mov qword ptr [rsp + 16], 0",
            "mov qword ptr [rsp + 24], 0",
            "mov qword ptr [rsp + 32], 0",
            "mov [r15 + {ANCHOR_HEAD_OFF}], rsp",
            "mov rdi, rsi",
            "mov rsi, rdx",
            "call {io_wait_fn}",
            "mov r10, [rsp + 0]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rax, r15",
            "add rsp, 48",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            io_wait_fn = sym baml_rt_io_wait,
        );
    }

    /// Calls a `ProgramInitFn(worker)` with `r15 = worker` (so compiled
    /// `baml_program_init` preserves migrated `r15`) and returns the post-call `r15`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_call_program_init(
        _worker: *mut OSWorker,
        _init_fn: ProgramInitFn,
    ) -> *mut OSWorker {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push r15",
            "sub rsp, 8",
            "mov r15, rdi",
            "call rsi",
            "mov rax, r15",
            "add rsp, 8",
            "pop r15",
            "pop rbp",
            "ret",
        );
    }
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
pub(crate) use x86_64_sysv_bridges::{program_init_trampoline, root_init_and_run_entry};

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
#[allow(dead_code)]
pub(crate) unsafe extern "C" fn program_init_trampoline(
    worker: *mut c_void,
    init_fn_as_args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    // SAFETY: Caller passes a valid `ProgramInitFn` pointer in `init_fn_as_args`.
    let init_fn: ProgramInitFn = unsafe { std::mem::transmute(init_fn_as_args) };
    // SAFETY: Caller guarantees `worker` is valid.
    unsafe { init_fn(worker) };
}

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
#[allow(dead_code)]
pub(crate) unsafe extern "C" fn root_init_and_run_entry(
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

/// Migration-safe Rust wrapper around [`baml_rt_program_init_once`] that preserves
/// the Rust caller's callee-saved pinned worker register (`x21` / `r15`) and
/// returns the live post-migration `*mut OSWorker`.
pub unsafe fn task_program_init_once(
    worker: *mut OSWorker,
    init_fn: ProgramInitFn,
) -> *mut OSWorker {
    // SAFETY: Caller guarantees `worker` is valid.
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    #[cfg(target_arch = "aarch64")]
    // SAFETY: Invokes naked aarch64 bridge with valid `worker` and `init_fn`.
    let post = unsafe {
        aarch64_bridges::bridge_program_init_once(worker.cast::<OSWorkerHeader>(), Some(init_fn))
    };
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    // SAFETY: Invokes naked x86_64 SysV bridge with valid `worker` and `init_fn`.
    let post = unsafe {
        x86_64_sysv_bridges::bridge_program_init_once(
            worker.cast::<OSWorkerHeader>(),
            Some(init_fn),
        )
    };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    // SAFETY: Fallback direct Rust call on unsupported targets.
    let post = unsafe {
        baml_rt_program_init_once_rust(worker.cast::<OSWorkerHeader>(), Some(init_fn))
            .cast::<OSWorker>()
    };
    // SAFETY: `task` is non-moving; reload live worker if task migrated.
    unsafe { reload_live_worker(task, post) }
}

/// Awaits `future` inside the active [`BexTask`] without blocking its [`OSWorker`],
/// returning `(post_migration_worker, settled_value)`.
///
/// If the awaited future settled with an error or cancellation, the exception is
/// placed on the returned [`OSWorker`].
pub unsafe fn task_await_future(
    worker: *mut OSWorker,
    future: Value,
    shielded: bool,
) -> (*mut OSWorker, Value) {
    #[cfg(target_arch = "aarch64")]
    {
        let mut res = Value::NULL;
        let (hdr, pay) = value_to_parts(future);
        // SAFETY: Invokes naked aarch64 await bridge with sentinel `AnchorSegment`.
        let new_worker = unsafe {
            aarch64_bridges::bridge_await_slow(
                worker,
                hdr,
                pay,
                usize::from(shielded),
                &raw mut res,
            )
        };
        (new_worker, res)
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        let mut res = Value::NULL;
        let (hdr, pay) = value_to_parts(future);
        // SAFETY: Invokes naked x86_64 SysV await bridge with sentinel `AnchorSegment`.
        let new_worker = unsafe {
            x86_64_sysv_bridges::bridge_await_slow(
                worker,
                hdr,
                pay,
                usize::from(shielded),
                &raw mut res,
            )
        };
        (new_worker, res)
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let _ = (future, shielded);
        (worker, Value::NULL)
    }
}

/// Suspends the active [`BexTask`] for `delay_ns` nanoseconds via the [`Scheduler`]
/// timer heap and returns the live (possibly migrated) `*mut OSWorker`.
pub unsafe fn task_sleep_ns(worker: *mut OSWorker, delay_ns: i64, shielded: bool) -> *mut OSWorker {
    #[cfg(target_arch = "aarch64")]
    {
        let (hdr, pay) = value_to_parts(Value::int(delay_ns));
        // SAFETY: Invokes naked aarch64 sleep bridge with sentinel `AnchorSegment`.
        unsafe { aarch64_bridges::bridge_sleep(worker, hdr, pay, usize::from(shielded)) }
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        let (hdr, pay) = value_to_parts(Value::int(delay_ns));
        // SAFETY: Invokes naked x86_64 SysV sleep bridge with sentinel `AnchorSegment`.
        unsafe { x86_64_sysv_bridges::bridge_sleep(worker, hdr, pay, usize::from(shielded)) }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let _ = (delay_ns, shielded);
        worker
    }
}

/// Cooperatively yields the active [`BexTask`] to the [`Scheduler`] global queue
/// and returns the live (possibly migrated) `*mut OSWorker`.
pub unsafe fn task_yield(worker: *mut OSWorker) -> *mut OSWorker {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: Invokes naked aarch64 yield bridge with sentinel `AnchorSegment`.
        unsafe { aarch64_bridges::bridge_yield(worker) }
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        // SAFETY: Invokes naked x86_64 SysV yield bridge with sentinel `AnchorSegment`.
        unsafe { x86_64_sysv_bridges::bridge_yield(worker) }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        worker
    }
}

/// Parks the active [`BexTask`] on an IO wait (`baml_rt_io_wait`) and returns
/// the live (possibly migrated) `*mut OSWorker`.
pub unsafe fn task_io_wait(
    worker: *mut OSWorker,
    op_ptr: usize,
    shielded_flag: usize,
) -> *mut OSWorker {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: Invokes naked aarch64 io_wait bridge with sentinel `AnchorSegment`.
        unsafe { aarch64_bridges::bridge_io_wait(worker, op_ptr, shielded_flag) }
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        // SAFETY: Invokes naked x86_64 SysV io_wait bridge with sentinel `AnchorSegment`.
        unsafe { x86_64_sysv_bridges::bridge_io_wait(worker, op_ptr, shielded_flag) }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let _ = (op_ptr, shielded_flag);
        worker
    }
}

/// Spawns a child [`BexTask`] executing callable `body` (`ClosureObject`,
/// `RawFunctionObject`, or `BoundMethodObject`) via direct-call [`crate::baml_rt_spawn_closure`]
/// (zero `SwitchFrame` stack switch!) and returns `(worker, future_value)`.
pub unsafe fn task_spawn_simple(worker: *mut OSWorker, body: Value) -> (*mut OSWorker, Value) {
    let mut future = Value::NULL;
    let (hdr, pay) = bex2_abi::value_to_parts(body);
    // SAFETY: Caller guarantees `worker` is valid and anchored.
    unsafe { crate::baml_rt_spawn_closure(worker, hdr, pay, &raw mut future) };
    (worker, future)
}

/// Invokes a [`ProgramInitFn`] inside the active [`BexTask`] and returns the live
/// (possibly migrated) `*mut OSWorker`.
pub unsafe fn call_program_init_in_task(
    worker: *mut OSWorker,
    init_fn: ProgramInitFn,
) -> *mut OSWorker {
    // SAFETY: Caller guarantees `worker` is valid.
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    #[cfg(target_arch = "aarch64")]
    // SAFETY: Invokes naked aarch64 program init bridge with valid `worker` and `init_fn`.
    let post = unsafe { aarch64_bridges::bridge_call_program_init(worker, init_fn) };
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    // SAFETY: Invokes naked x86_64 SysV program init bridge with valid `worker` and `init_fn`.
    let post = unsafe { x86_64_sysv_bridges::bridge_call_program_init(worker, init_fn) };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let post = {
        // SAFETY: Fallback direct call on unsupported targets.
        unsafe { init_fn(worker.cast::<c_void>()) };
        worker
    };
    // SAFETY: `task` is non-moving; reload live worker if task migrated.
    unsafe { reload_live_worker(task, post) }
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
    // SAFETY: `baml_rt_rust_closure_trampoline` is a valid function pointer.
    let entry = unsafe {
        EntryPoint::from_ptr(
            NonNull::new(baml_rt_rust_closure_trampoline as *const () as *mut u8)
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
pub unsafe extern "C" fn baml_rt_rust_closure_trampoline(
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
pub unsafe extern "C" fn baml_rt_rust_closure_trampoline(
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

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
pub unsafe extern "C" fn baml_rt_rust_closure_trampoline(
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

// ============================================================================
// Two-Phase Zero-Rust-Frame Async Rust Closures (Host Callbacks)
// ============================================================================

/// `RustAsyncStartFn` returned a value synchronously in `*out`.
pub const ASYNC_START_READY: u64 = 0;
/// `RustAsyncStartFn` raised an exception on `worker`.
pub const ASYNC_START_THREW: u64 = 1;
/// `RustAsyncStartFn` started a `NativeAsyncOp` (`op_ptr`) that the naked
/// trampoline must await via `baml_rt_async_await(op_ptr, 0)` at `rust_depth == 0`.
pub const ASYNC_START_PENDING: u64 = 2;

/// Outcome of a two-phase async Rust closure start phase.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RustAsyncStartOutcome {
    /// [`ASYNC_START_READY`], [`ASYNC_START_THREW`], or [`ASYNC_START_PENDING`].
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
pub type RustAsyncStartFn = unsafe extern "C" fn(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> RustAsyncStartOutcome;

/// Allocates a `ClosureObject` backed by a two-phase [`RustAsyncStartFn`]
/// (stored as an `int` in `captures[0]`) followed by user `captures` in
/// `captures[1..]`.
pub fn alloc_rust_async_closure(
    worker: &mut OSWorker,
    target: RustAsyncStartFn,
    captures: &[Value],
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
    // SAFETY: `all_caps` contains valid `Value`s rooted in the newly allocated closure.
    unsafe { worker.alloc_closure_from_values(entry, None, CalleeLayout::EMPTY, &[], &all_caps) }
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
pub unsafe extern "C" fn baml_rt_rust_async_closure_trampoline(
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
        // Call start phase: (worker=x0, args=x1, argc=x2, out=x3, out_outcome=sp+80) -> live worker in x0.
        "add x4, sp, #80",
        "bl {dispatch}",
        // Restore rust_depth unconditionally (zero Rust frames left on stack).
        "ldr w11, [sp, #44]",
        "str w11, [x0, #{RUST_DEPTH_OFF}]",
        // Check if start returned ASYNC_START_PENDING.
        "ldr x11, [sp, #80]",
        "cmp x11, #{PENDING_TAG}",
        "b.ne 3f",
        // Await op_ptr via baml_rt_async_await(op_ptr, 0) with x21 = live worker.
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
        // Shared epilogue: x0 = live post-migration worker.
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
        cleanup_inline_op = sym crate::scheduler::cleanup_rejected_inline_async_op,
    );
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
pub unsafe extern "C" fn baml_rt_rust_async_closure_trampoline(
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
        // Call start phase: (worker=rdi, args=rsi, argc=rdx, out=rcx, out_outcome=rsp+80) -> live worker in rax.
        "lea r8, [rsp + 80]",
        "call {dispatch}",
        // Restore rust_depth unconditionally (zero Rust frames left on stack).
        "mov r11d, dword ptr [rsp + 44]",
        "mov dword ptr [rax + {RUST_DEPTH_OFF}], r11d",
        // Check if start returned ASYNC_START_PENDING.
        "cmp qword ptr [rsp + 80], {PENDING_TAG}",
        "jne 4f",
        // Await op_ptr via baml_rt_async_await(op_ptr, 0) with r15 = live worker.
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
        // Shared epilogue: rax = live post-migration worker.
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
        cleanup_inline_op = sym crate::scheduler::cleanup_rejected_inline_async_op,
    );
}

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
pub unsafe extern "C" fn baml_rt_rust_async_closure_trampoline(
    worker: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let w = worker.cast::<OSWorker>();
    let mut outcome = RustAsyncStartOutcome::ready();
    let _ = unsafe {
        dispatch_rust_async_closure_trampoline(w, args, arg_count, out, &raw mut outcome)
    };
}

unsafe extern "C" fn dispatch_rust_async_closure_trampoline(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    out_outcome: *mut RustAsyncStartOutcome,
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
    let target: RustAsyncStartFn = unsafe { std::mem::transmute(fn_addr as usize) };
    let outcome = unsafe { target(worker, args, arg_count, out) };
    if !out_outcome.is_null() {
        unsafe { *out_outcome = outcome };
    }
    worker
}
