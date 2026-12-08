//! Two-tier package `$init` once-guard and dynamic loading/grafting
//! [`PackageInitTable`] owned per-[`bex2_abi::Runtime`] on [`Scheduler`].
//!
//! ## Architecture
//! - **Tier 1 (Static AOT `baml_program_init`)**:
//!   - Runs inside a real [`BexTask`] after [`bex2_abi::Runtime`] + [`OSWorker`]
//!     pool + [`Scheduler`] are up, so static `$init` can freely `spawn`, `await`,
//!     `sleep`, suspend on async I/O, and migrate across [`OSWorker`]s.
//!   - Guarded per-[`bex2_abi::Runtime`] via `static_init_done: AtomicBool`
//!     (NEVER a `.bss` process-global static). Once static init succeeds,
//!     `baml_rt_program_init_once` and `baml_rt_pkg_init_begin` for any
//!     `pkg_id < static_pkg_count` return immediately with **zero locks**.
//!   - If a second [`BexTask`] races while static init is in flight, it awaits
//!     the static init [`bex2_heap_types::FutureObject`] without blocking its
//!     [`OSWorker`]. If static init throws an exception, the failure is recorded
//!     in `Failed { error, context }` (GC-rooted!) and propagated to all waiters
//!     and subsequent callers.
//! - **Tier 2 (Dynamic Loading / Grafting `PackageInitTable`)**:
//!   - Tracks dynamic packages (`pkg_id >= static_pkg_count`) in an append-only
//!     vector completely separate from `Runtime.globals_ptr`, so Cheney GC never
//!     scans finished (`Done`) or uninitialized (`Uninit`) guards.
//!   - Only active `Initializing { future }` and `Failed { error, context }`
//!     [`Value`]s are visited by the Stop-The-World `ExtraRootVisitorFn` (both
//!     pointer forwarding in pass 1 and `StringSliceObject` flattening in pass 2).
//!   - Tracks `owner_task: *mut BexTask` (NOT `worker_id`), so cycle detection
//!     remains exact even when a [`BexTask`] suspends and migrates across
//!     [`OSWorker`]s mid-initialization.
//!   - Zero-alloc-under-lock STW invariant: the internal mutex is NEVER held
//!     across heap allocation, GC safepoints, or task suspension.

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::ThreadId,
};

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_abi::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, OS_WORKER_ANCHOR_HEAD_OFFSET,
    value_to_parts,
};
use bex2_abi::{OSWorker, OSWorkerHeader, ProgramInitFn, RtPanic, TrampolineFn, value_layout};
use bex2_heap::RootVisitor;
use bex2_heap_types::{
    CalleeLayout, ClosureObject, EntryPoint, FUTURE_ERROR, FUTURE_READY, ObjectLayout, Value,
};

use crate::{
    future::{future_settle, value_as_future},
    scheduler::Scheduler,
    task::{BexTask, BexTaskSlab},
};

// ============================================================================
// C-ABI Status Codes Returned by `baml_rt_pkg_init_begin`
// ============================================================================

/// Package is already initialized (`Done`), covered by completed static init,
/// or re-entered on the same [`BexTask`] through a passthrough (`has_own_init == false`)
/// prelude cycle. Caller should skip running `$init`.
pub const PKG_INIT_SKIP: u8 = 0;

/// Caller atomically claimed `Uninit -> Initializing` for this package and MUST
/// initialize its dependencies, run its own `$init` body (if any), and finish by
/// calling [`baml_rt_pkg_init_end`].
pub const PKG_INIT_RUN: u8 = 1;

/// Another [`BexTask`] (`owner_task != current_task`) is currently initializing
/// this package. The active [`bex2_heap_types::FutureObject`] has been written
/// into `*out_wait_future`; caller should await it via `baml_rt_await_slow`
/// without blocking its [`OSWorker`].
pub const PKG_INIT_WAIT: u8 = 2;

/// Initialization failed due to a real `InitCycle` (`owner_task == current_task`
/// with `has_own_init == true`), a prior `Failed` initialization, or an unrun
/// static package dependency. The exception has been stored on `worker`.
pub const PKG_INIT_ERROR: u8 = 3;

// ============================================================================
// PackageInitState & Per-Runtime PackageInitTable
// ============================================================================

/// Lifecycle state of static program init or a single dynamically loaded package.
#[derive(Debug, Clone, Copy)]
pub enum PackageInitState {
    /// Not yet initialized.
    Uninit,
    /// Currently initializing on `owner_task` (or `owner_thread` when outside a `BexTask`).
    Initializing {
        /// Owning [`BexTask`] (NEVER `worker_id`, because a task can migrate on I/O).
        /// Null only when started on a raw OS thread outside any `BexTask`.
        owner_task: *mut BexTask,
        /// Owning OS thread ID (used for cycle detection ONLY when `owner_task` is null,
        /// preventing `null == null` false cycle classification across concurrent non-task threads).
        owner_thread: ThreadId,
        /// `false` for passthrough/prelude packages (re-entry cycles are legal);
        /// `true` for packages with their own `$init` logic (re-entry is a cycle error).
        has_own_init: bool,
        /// Pending [`bex2_heap_types::FutureObject`] awaited by racing [`BexTask`]s
        /// (GC-rooted while `Initializing`).
        future: Value,
    },
    /// Successfully initialized; zero heap references retained.
    Done,
    /// Initialization threw an exception; error and context stay GC-rooted for
    /// propagation to all subsequent callers.
    Failed {
        /// Thrown error [`Value`] (GC-rooted).
        error: Value,
        /// Thrown exception context [`Value`] (GC-rooted).
        context: Value,
    },
}

unsafe impl Send for PackageInitState {}
unsafe impl Sync for PackageInitState {}

/// One dynamic package entry (`pkg_id >= static_pkg_count`).
#[derive(Debug, Clone, Copy)]
pub struct DynamicPackageSlot {
    /// Default `has_own_init` recorded when allocated via [`allocate_dynamic_package_id`].
    pub default_has_own_init: bool,
    /// Current initialization state of this dynamic package.
    pub state: PackageInitState,
}

struct PackageInitInner {
    static_state: PackageInitState,
    dynamic_entries: Vec<DynamicPackageSlot>,
}

/// Per-[`bex2_abi::Runtime`] two-tier package `$init` coordinator owned by [`Scheduler`].
///
/// Completely separate from `Runtime.globals_ptr` so Cheney GC never scans
/// completed guards and only visits active `Initializing.future` and
/// `Failed.{error, context}` [`Value`]s.
pub struct PackageInitTable {
    /// Fast-path lock-free flag set (`Release`) ONLY once static `baml_program_init`
    /// completes without throwing an exception.
    static_init_done: AtomicBool,
    /// Count of statically compiled packages (`0..static_pkg_count`) covered by
    /// `baml_program_init`.
    static_pkg_count: AtomicU32,
    /// Cold-path state protected by a short-lived mutex that is NEVER held across
    /// heap allocation, Stop-The-World GC safepoints, or task suspension.
    state: Mutex<PackageInitInner>,
}

unsafe impl Send for PackageInitTable {}
unsafe impl Sync for PackageInitTable {}

impl PackageInitTable {
    /// Creates an empty [`PackageInitTable`] with `static_pkg_count == 0`.
    pub fn new() -> Self {
        Self {
            static_init_done: AtomicBool::new(false),
            static_pkg_count: AtomicU32::new(0),
            state: Mutex::new(PackageInitInner {
                static_state: PackageInitState::Uninit,
                dynamic_entries: Vec::new(),
            }),
        }
    }

    /// Lock-free fast-path check: returns `true` iff Tier-1 static
    /// `baml_program_init` has completed successfully on this [`bex2_abi::Runtime`].
    #[inline]
    pub fn is_static_init_done(&self) -> bool {
        self.static_init_done.load(Ordering::Acquire)
    }

    /// Returns the configured number of statically compiled packages
    /// (`0..static_pkg_count`).
    #[inline]
    pub fn static_pkg_count(&self) -> u32 {
        self.static_pkg_count.load(Ordering::Acquire)
    }

    /// Configures the number of statically compiled packages covered by
    /// `baml_program_init`. Should be called before allocating dynamic package IDs.
    pub fn set_static_pkg_count(&self, count: u32) {
        let guard = self.state.lock().unwrap();
        debug_assert!(
            guard.dynamic_entries.is_empty(),
            "set_static_pkg_count called after dynamic packages were already allocated"
        );
        self.static_pkg_count.store(count, Ordering::Release);
        drop(guard);
    }

    /// Appends a new `Uninit` dynamic package slot and returns its assigned
    /// `pkg_id` (`static_pkg_count + index`).
    pub fn allocate_dynamic_package_id(&self, has_own_init: bool) -> u32 {
        let mut guard = self.state.lock().unwrap();
        let static_count = self.static_pkg_count.load(Ordering::Acquire);
        let dyn_idx = u32::try_from(guard.dynamic_entries.len())
            .expect("dynamic package count overflowed u32");
        let pkg_id = static_count
            .checked_add(dyn_idx)
            .expect("package id overflowed u32");
        guard.dynamic_entries.push(DynamicPackageSlot {
            default_has_own_init: has_own_init,
            state: PackageInitState::Uninit,
        });
        pkg_id
    }

    /// Returns the number of allocated dynamic package slots.
    pub fn dynamic_package_count(&self) -> usize {
        self.state.lock().unwrap().dynamic_entries.len()
    }

    /// Visits every active `Initializing.future` and `Failed.{error, context}`
    /// [`Value`] during Stop-The-World Cheney GC (both pass-1 pointer forwarding
    /// and pass-2 `StringSliceObject` flattening).
    ///
    /// # Safety
    /// Must ONLY be called during Stop-The-World GC while all [`OSWorker`]s are stopped.
    pub unsafe fn visit_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        // Safe to lock during STW: no OSWorker holds `self.state` across heap
        // allocation, safepoints, or task suspension.
        let mut guard = self.state.lock().unwrap();
        unsafe { visit_init_state(&mut guard.static_state, visitor) };
        for slot in &mut guard.dynamic_entries {
            unsafe { visit_init_state(&mut slot.state, visitor) };
        }
    }

    /// Claims Tier-1 static initialization on behalf of a fresh root [`BexTask`]
    /// so [`Scheduler::run_program_init_once`] can execute `baml_program_init` on
    /// a completely clean `BexTaskStack` with zero Rust frames.
    ///
    /// Returns `Some(root_task)` iff this call transitioned `Uninit -> Initializing`.
    /// Returns `None` if static init is already `Done` or `Failed` (setting any
    /// failure exception on `worker`), or after waiting for another owner to finish.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub(crate) unsafe fn claim_static_init_for_root(
        &self,
        worker: &mut OSWorker,
        tasks: &BexTaskSlab,
    ) -> Option<*mut BexTask> {
        enum ClaimAction {
            Done,
            NeedAlloc,
            Claimed(*mut BexTask),
            Wait,
            Failed(Value, Value),
        }

        let current_thread = std::thread::current().id();
        let mut prealloc_future: Option<Value> = None;
        let mut prealloc_task: Option<*mut BexTask> = None;

        loop {
            let action = {
                let mut guard = self.state.lock().unwrap();
                match guard.static_state {
                    PackageInitState::Done => ClaimAction::Done,
                    PackageInitState::Uninit => {
                        if let (Some(future_val), Some(root_task)) =
                            (prealloc_future.take(), prealloc_task.take())
                        {
                            guard.static_state = PackageInitState::Initializing {
                                owner_task: root_task,
                                owner_thread: current_thread,
                                has_own_init: true,
                                future: future_val,
                            };
                            ClaimAction::Claimed(root_task)
                        } else {
                            ClaimAction::NeedAlloc
                        }
                    }
                    PackageInitState::Initializing { .. } => ClaimAction::Wait,
                    PackageInitState::Failed { error, context } => {
                        ClaimAction::Failed(error, context)
                    }
                }
            };

            match action {
                ClaimAction::Done => {
                    if let Some(unused_task) = prealloc_task.take() {
                        unsafe { tasks.free(unused_task) };
                    }
                    return None;
                }
                ClaimAction::NeedAlloc => {
                    if prealloc_future.is_none() {
                        prealloc_future = Some(worker.alloc_future_val(ptr::null_mut()));
                    }
                    if prealloc_task.is_none() {
                        prealloc_task = Some(tasks.allocate());
                    }
                }
                ClaimAction::Claimed(root_task) => return Some(root_task),
                ClaimAction::Wait => {
                    if let Some(unused_task) = prealloc_task.take() {
                        unsafe { tasks.free(unused_task) };
                    }
                    unsafe { self.wait_static_outside_task(std::ptr::from_mut(worker)) };
                    return None;
                }
                ClaimAction::Failed(error, context) => {
                    if let Some(unused_task) = prealloc_task.take() {
                        unsafe { tasks.free(unused_task) };
                    }
                    worker.rethrow_exception(error, context);
                    return None;
                }
            }
        }
    }

    /// Finalizes Tier-1 static initialization started via [`Self::claim_static_init_for_root`],
    /// transitioning `Initializing -> Done | Failed` and settling the waiter future.
    pub(crate) unsafe fn complete_static_init_for_root(
        &self,
        scheduler: &Scheduler,
        has_exc: bool,
        error: Value,
        context: Value,
    ) {
        let future_val = {
            let mut guard = self.state.lock().unwrap();
            let prev_future = match guard.static_state {
                PackageInitState::Initializing { future, .. } => future,
                _ => Value::NULL,
            };
            if !has_exc {
                guard.static_state = PackageInitState::Done;
                self.static_init_done.store(true, Ordering::Release);
            } else {
                guard.static_state = PackageInitState::Failed { error, context };
            }
            prev_future
        };

        if let Some(future_ptr) = value_as_future(future_val) {
            if !has_exc {
                unsafe {
                    future_settle(
                        &scheduler.runtime.heap,
                        future_ptr,
                        FUTURE_READY,
                        Value::NULL,
                        Value::NULL,
                        &scheduler.waiters,
                        |t, g| scheduler.wake_task(t, g),
                    );
                }
            } else {
                unsafe {
                    future_settle(
                        &scheduler.runtime.heap,
                        future_ptr,
                        FUTURE_ERROR,
                        error,
                        context,
                        &scheduler.waiters,
                        |t, g| scheduler.wake_task(t, g),
                    );
                }
            }
        }
    }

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
                                owner_task: current_task,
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
                        if is_same_init_owner(owner_task, owner_thread, current_task) {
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
                    let future_val = unsafe { (&mut *worker).alloc_future_val(ptr::null_mut()) };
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
    unsafe fn wait_static_outside_task(&self, worker: *mut OSWorker) {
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

    /// Tier-2 `begin` state transition for [`baml_rt_pkg_init_begin`].
    unsafe fn begin_pkg_init(
        &self,
        worker: *mut OSWorker,
        pkg_id: u32,
        has_own_init: bool,
        out_wait_future: *mut Value,
    ) -> u8 {
        enum DynBegin {
            Skip,
            Run,
            Wait(Value),
            CycleError,
            Failed(Value, Value),
            NeedAlloc,
        }

        let static_count = self.static_pkg_count.load(Ordering::Acquire);
        if pkg_id < static_count {
            // Fast path: 0 locks once static init completed!
            if self.static_init_done.load(Ordering::Acquire) {
                return PKG_INIT_SKIP;
            }
            return unsafe {
                self.begin_static_pkg_slow(worker, pkg_id, has_own_init, out_wait_future)
            };
        }

        let current_task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
        let current_thread = std::thread::current().id();
        let dyn_idx = (pkg_id - static_count) as usize;
        let mut prealloc_future: Option<Value> = None;

        loop {
            let action = {
                let mut guard = self.state.lock().unwrap();
                if dyn_idx >= guard.dynamic_entries.len() {
                    guard
                        .dynamic_entries
                        .resize_with(dyn_idx + 1, || DynamicPackageSlot {
                            default_has_own_init: has_own_init,
                            state: PackageInitState::Uninit,
                        });
                }
                match guard.dynamic_entries[dyn_idx].state {
                    PackageInitState::Done => DynBegin::Skip,
                    PackageInitState::Uninit => {
                        if let Some(future_val) = prealloc_future.take() {
                            guard.dynamic_entries[dyn_idx].state = PackageInitState::Initializing {
                                owner_task: current_task,
                                owner_thread: current_thread,
                                has_own_init,
                                future: future_val,
                            };
                            DynBegin::Run
                        } else {
                            DynBegin::NeedAlloc
                        }
                    }
                    PackageInitState::Initializing {
                        owner_task,
                        owner_thread,
                        has_own_init: slot_has_own_init,
                        future,
                    } => {
                        if is_same_init_owner(owner_task, owner_thread, current_task) {
                            if !slot_has_own_init {
                                // Harmless prelude passthrough cycle!
                                DynBegin::Skip
                            } else {
                                DynBegin::CycleError
                            }
                        } else {
                            DynBegin::Wait(future)
                        }
                    }
                    PackageInitState::Failed { error, context } => DynBegin::Failed(error, context),
                }
            };

            match action {
                DynBegin::NeedAlloc => {
                    // Allocate FutureObject OUTSIDE `self.state` mutex (STW GC safe!).
                    let future_val = unsafe { (&mut *worker).alloc_future_val(ptr::null_mut()) };
                    prealloc_future = Some(future_val);
                }
                DynBegin::Skip => return PKG_INIT_SKIP,
                DynBegin::Run => return PKG_INIT_RUN,
                DynBegin::Wait(wait_future) => {
                    if !out_wait_future.is_null() {
                        unsafe { *out_wait_future = wait_future };
                    }
                    return PKG_INIT_WAIT;
                }
                DynBegin::CycleError => {
                    let msg = format!("cyclic package initialization detected (pkg_id={pkg_id})");
                    unsafe { (&mut *worker).throw_panic(RtPanic::UserPanic(&msg)) };
                    return PKG_INIT_ERROR;
                }
                DynBegin::Failed(error, context) => {
                    unsafe { (&mut *worker).rethrow_exception(error, context) };
                    return PKG_INIT_ERROR;
                }
            }
        }
    }

    /// Slow path when `pkg_id < static_pkg_count` and `static_init_done == false`.
    unsafe fn begin_static_pkg_slow(
        &self,
        worker: *mut OSWorker,
        pkg_id: u32,
        has_own_init: bool,
        out_wait_future: *mut Value,
    ) -> u8 {
        enum StaticPkgAction {
            Skip,
            Wait(Value),
            CycleError,
            NotInitialized,
            Failed(Value, Value),
        }

        let current_task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };

        let action = {
            let guard = self.state.lock().unwrap();
            match guard.static_state {
                PackageInitState::Done => StaticPkgAction::Skip,
                PackageInitState::Uninit => StaticPkgAction::NotInitialized,
                PackageInitState::Initializing {
                    owner_task,
                    owner_thread,
                    future,
                    ..
                } => {
                    if is_same_init_owner(owner_task, owner_thread, current_task) {
                        if !has_own_init {
                            StaticPkgAction::Skip
                        } else {
                            StaticPkgAction::CycleError
                        }
                    } else {
                        StaticPkgAction::Wait(future)
                    }
                }
                PackageInitState::Failed { error, context } => {
                    StaticPkgAction::Failed(error, context)
                }
            }
        };

        match action {
            StaticPkgAction::Skip => PKG_INIT_SKIP,
            StaticPkgAction::Wait(wait_future) => {
                if !out_wait_future.is_null() {
                    unsafe { *out_wait_future = wait_future };
                }
                PKG_INIT_WAIT
            }
            StaticPkgAction::CycleError => {
                let msg =
                    format!("cyclic static package initialization detected (pkg_id={pkg_id})");
                unsafe { (&mut *worker).throw_panic(RtPanic::UserPanic(&msg)) };
                PKG_INIT_ERROR
            }
            StaticPkgAction::NotInitialized => {
                let msg =
                    format!("static package {pkg_id} referenced before baml_program_init ran");
                unsafe { (&mut *worker).throw_panic(RtPanic::UserPanic(&msg)) };
                PKG_INIT_ERROR
            }
            StaticPkgAction::Failed(error, context) => {
                unsafe { (&mut *worker).rethrow_exception(error, context) };
                PKG_INIT_ERROR
            }
        }
    }

    /// Tier-2 `end` state transition for [`baml_rt_pkg_init_end`].
    unsafe fn end_pkg_init(&self, worker: *mut OSWorker, scheduler: &Scheduler, pkg_id: u32) {
        let static_count = self.static_pkg_count.load(Ordering::Acquire);
        if pkg_id < static_count {
            return;
        }
        let dyn_idx = (pkg_id - static_count) as usize;
        let worker_ref = unsafe { &*worker };
        let has_exc = worker_ref.ext.has_exception != 0;
        let error = worker_ref.ext.thrown_value;
        let context = worker_ref.ext.thrown_context;

        let settled_future = {
            let mut guard = self.state.lock().unwrap();
            let Some(slot) = guard.dynamic_entries.get_mut(dyn_idx) else {
                return;
            };
            match slot.state {
                PackageInitState::Initializing { future, .. } => {
                    if !has_exc {
                        slot.state = PackageInitState::Done;
                    } else {
                        slot.state = PackageInitState::Failed { error, context };
                    }
                    Some(future)
                }
                _ => None,
            }
        };

        if let Some(future_val) = settled_future
            && let Some(future_ptr) = value_as_future(future_val)
        {
            if !has_exc {
                unsafe {
                    future_settle(
                        &scheduler.runtime.heap,
                        future_ptr,
                        FUTURE_READY,
                        Value::NULL,
                        Value::NULL,
                        &scheduler.waiters,
                        |t, g| scheduler.wake_task(t, g),
                    );
                }
            } else {
                unsafe {
                    future_settle(
                        &scheduler.runtime.heap,
                        future_ptr,
                        FUTURE_ERROR,
                        error,
                        context,
                        &scheduler.waiters,
                        |t, g| scheduler.wake_task(t, g),
                    );
                }
            }
        }
    }
}

impl Default for PackageInitTable {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
unsafe fn visit_init_state(state: &mut PackageInitState, visitor: &mut dyn RootVisitor) {
    match state {
        PackageInitState::Uninit | PackageInitState::Done => {}
        PackageInitState::Initializing { future, .. } => {
            unsafe { visitor.visit_value(future, false) };
        }
        PackageInitState::Failed { error, context } => unsafe {
            visitor.visit_value(error, false);
            visitor.visit_value(context, false);
        },
    }
}

#[inline]
fn is_same_init_owner(
    owner_task: *mut BexTask,
    owner_thread: ThreadId,
    current_task: *mut BexTask,
) -> bool {
    if !current_task.is_null() {
        owner_task == current_task
    } else {
        owner_task.is_null() && owner_thread == std::thread::current().id()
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

// ============================================================================
// Public Rust & C-ABI Exports
// ============================================================================

/// Allocates a fresh dynamic package ID (`static_pkg_count + idx`) in `Uninit` state
/// on `scheduler`'s per-[`bex2_abi::Runtime`] [`PackageInitTable`].
pub fn allocate_dynamic_package_id(scheduler: &Scheduler, has_own_init: bool) -> u32 {
    scheduler.pkg_init.allocate_dynamic_package_id(has_own_init)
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

/// Tier-2 dynamic package initialization guard entry.
///
/// Returns one of [`PKG_INIT_SKIP`], [`PKG_INIT_RUN`], [`PKG_INIT_WAIT`], or
/// [`PKG_INIT_ERROR`].
///
/// - When returning [`PKG_INIT_WAIT`], writes the active [`bex2_heap_types::FutureObject`]
///   [`Value`] into `*out_wait_future` so the caller can await it cleanly without
///   blocking its [`OSWorker`].
/// - When returning [`PKG_INIT_ERROR`], stores the cycle or prior failure exception
///   on `worker`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_pkg_init_begin(
    worker: *mut OSWorkerHeader,
    pkg_id: u32,
    has_own_init: u8,
    out_wait_future: *mut Value,
) -> u8 {
    if worker.is_null() {
        return PKG_INIT_SKIP;
    }
    let worker_ptr = worker.cast::<OSWorker>();
    let worker_ref = unsafe { &*worker_ptr };
    let Some(scheduler) = Scheduler::from_worker(worker_ref) else {
        return PKG_INIT_RUN;
    };
    unsafe {
        scheduler
            .pkg_init
            .begin_pkg_init(worker_ptr, pkg_id, has_own_init != 0, out_wait_future)
    }
}

/// Tier-2 dynamic package initialization guard exit.
///
/// Inspects `worker.has_exception`:
/// - `0`: transitions `Initializing -> Done` and settles the package's
///   [`bex2_heap_types::FutureObject`] as `Ready(Value::NULL)`, waking all waiting
///   [`BexTask`]s.
/// - non-zero: transitions `Initializing -> Failed { error, context }` (GC-rooted)
///   and settles the package's [`bex2_heap_types::FutureObject`] as
///   `Error(error, context)`, waking all waiting [`BexTask`]s with the exact failure.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_pkg_init_end(worker: *mut OSWorkerHeader, pkg_id: u32) {
    if worker.is_null() {
        return;
    }
    let worker_ptr = worker.cast::<OSWorker>();
    let worker_ref = unsafe { &*worker_ptr };
    let Some(scheduler) = Scheduler::from_worker(worker_ref) else {
        return;
    };
    unsafe {
        scheduler
            .pkg_init
            .end_pkg_init(worker_ptr, scheduler, pkg_id);
    }
}

// ============================================================================
// High-Level Dynamic Dependency-Graph Runner (for Dynamic Loaders / Grafters)
// ============================================================================

/// Descriptor for one dynamically loaded / grafted package supplied to
/// [`ensure_package_initialized`].
#[derive(Clone, Copy)]
pub struct DynamicPackageDesc<'a> {
    /// Package ID (`>= static_pkg_count`, allocated via [`allocate_dynamic_package_id`]).
    pub pkg_id: u32,
    /// `true` if this package has its own `$init` body (re-entering it on the same
    /// [`BexTask`] raises `InitCycle`); `false` for passthrough/prelude packages.
    pub has_own_init: bool,
    /// Direct dependency package IDs. Any `dep < static_pkg_count` short-circuits
    /// at zero cost once static init has completed.
    pub dependencies: &'a [u32],
    /// Optional `$init` routine executed once all `dependencies` are initialized.
    pub init_fn: Option<ProgramInitFn>,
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

    use bex2_abi::{
        OS_WORKER_ANCHOR_HEAD_OFFSET, OSWorker, OSWorkerHeader, ProgramInitFn, TrampolineFn,
    };
    use bex2_heap_types::Value;

    use super::{baml_rt_program_init_once, root_init_and_run_rust};
    use crate::{
        switch::{
            baml_rt_await_slow, baml_rt_io_wait, baml_rt_sleep, baml_rt_yield, return_to_scheduler,
        },
        task::PARK_OP_SPAWN_SIMPLE,
    };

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
        _future_hdr: usize,
        _future_pay: usize,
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
        _delay_hdr: usize,
        _delay_pay: usize,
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

    /// Internal naked park stub for Rust test helper [`super::task_spawn_simple`].
    #[unsafe(naked)]
    unsafe extern "C" fn park_spawn_simple(_body_hdr: usize, _body_pay: usize) {
        naked_asm!(
            "mov x2, xzr",
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_SPAWN_SIMPLE,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Invokes [`park_spawn_simple`] with `x21 = worker` and sentinel `AnchorSegment`,
    /// writes the spawned `FutureObject` `Value` to `*out_future`, and returns the
    /// post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_spawn_simple(
        _worker: *mut OSWorker,
        _body_hdr: usize,
        _body_pay: usize,
        _out_future: *mut Value,
    ) -> *mut OSWorker {
        naked_asm!(
            "sub sp, sp, #80",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x19, x3",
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
            "bl {spawn_fn}",
            "cbz x19, 1f",
            "stp x0, x1, [x19]",
            "1:",
            "ldr x9, [sp, #32]",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #80",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            spawn_fn = sym park_spawn_simple,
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

    /// Calls a `TrampolineFn(worker, args, arg_count, out, null, 0)` with `x21 = worker` and
    /// returns the post-call `x21`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_call_trampoline(
        _worker: *mut OSWorker,
        _trampoline: TrampolineFn,
        _args: *const Value,
        _arg_count: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        naked_asm!(
            "sub sp, sp, #32",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x19, x1",
            "mov x21, x0",
            "mov x1, x2",
            "mov x2, x3",
            "mov x3, x4",
            "mov x4, #0",
            "mov x5, #0",
            "blr x19",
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

    use bex2_abi::{
        OS_WORKER_ANCHOR_HEAD_OFFSET, OSWorker, OSWorkerHeader, ProgramInitFn, TrampolineFn,
    };
    use bex2_heap_types::Value;

    use super::{baml_rt_program_init_once, root_init_and_run_rust};
    use crate::{
        switch::{
            baml_rt_await_slow, baml_rt_io_wait, baml_rt_sleep, baml_rt_yield, return_to_scheduler,
        },
        task::PARK_OP_SPAWN_SIMPLE,
    };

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
        _future_hdr: usize,
        _future_pay: usize,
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
        _delay_hdr: usize,
        _delay_pay: usize,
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

    /// Internal naked park stub for Rust test helper [`super::task_spawn_simple`].
    #[unsafe(naked)]
    unsafe extern "C" fn park_spawn_simple(_body_hdr: usize, _body_pay: usize) {
        naked_asm!(
            "xor edx, edx",
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_SPAWN_SIMPLE,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Invokes [`park_spawn_simple`] with `r15 = worker` and sentinel `AnchorSegment`,
    /// writes the spawned `FutureObject` `Value` to `*out_future`, and returns the
    /// post-migration `*mut OSWorker`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_spawn_simple(
        _worker: *mut OSWorker,
        _body_hdr: usize,
        _body_pay: usize,
        _out_future: *mut Value,
    ) -> *mut OSWorker {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "sub rsp, 48",
            "mov rbx, rcx",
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
            "call {spawn_fn}",
            "test rbx, rbx",
            "jz 2f",
            "mov [rbx + 0], rax",
            "mov [rbx + 8], rdx",
            "2:",
            "mov r10, [rsp + 0]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rax, r15",
            "add rsp, 48",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            spawn_fn = sym park_spawn_simple,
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

    /// Calls a `TrampolineFn(worker, args, argc, out, null, 0)` with `r15 = worker` and
    /// returns the post-call `r15`.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge_call_trampoline(
        _worker: *mut OSWorker,
        _trampoline: TrampolineFn,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "mov rbx, rsi",
            "mov r15, rdi",
            "mov rsi, rdx",
            "mov rdx, rcx",
            "mov rcx, r8",
            "xor r8d, r8d",
            "xor r9d, r9d",
            "call rbx",
            "mov rax, r15",
            "pop r15",
            "pop rbx",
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
/// `RawFunctionObject`, or `BoundMethodObject`) and returns
/// `(post_migration_worker, future_value)`.
pub unsafe fn task_spawn_simple(worker: *mut OSWorker, body: Value) -> (*mut OSWorker, Value) {
    #[cfg(target_arch = "aarch64")]
    {
        let mut future = Value::NULL;
        let (hdr, pay) = value_to_parts(body);
        // SAFETY: Invokes naked aarch64 spawn bridge with sentinel `AnchorSegment`.
        let new_worker =
            unsafe { aarch64_bridges::bridge_spawn_simple(worker, hdr, pay, &raw mut future) };
        (new_worker, future)
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        let mut future = Value::NULL;
        let (hdr, pay) = value_to_parts(body);
        // SAFETY: Invokes naked x86_64 SysV spawn bridge with sentinel `AnchorSegment`.
        let new_worker =
            unsafe { x86_64_sysv_bridges::bridge_spawn_simple(worker, hdr, pay, &raw mut future) };
        (new_worker, future)
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let _ = body;
        (worker, Value::NULL)
    }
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

/// Invokes a [`TrampolineFn`] inside the active [`BexTask`] and returns the live
/// (possibly migrated) `*mut OSWorker`.
pub unsafe fn call_trampoline_in_task(
    worker: *mut OSWorker,
    trampoline: TrampolineFn,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker {
    // SAFETY: Caller guarantees `worker` is valid.
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    #[cfg(target_arch = "aarch64")]
    // SAFETY: Invokes naked aarch64 trampoline bridge with valid arguments.
    let post = unsafe {
        aarch64_bridges::bridge_call_trampoline(worker, trampoline, args, arg_count, out)
    };
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    // SAFETY: Invokes naked x86_64 SysV trampoline bridge with valid arguments.
    let post = unsafe {
        x86_64_sysv_bridges::bridge_call_trampoline(worker, trampoline, args, arg_count, out)
    };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let post = {
        // SAFETY: Fallback direct call on unsupported targets.
        unsafe {
            trampoline(
                worker.cast::<c_void>(),
                args,
                arg_count,
                out,
                ptr::null(),
                0,
            );
        }
        worker
    };
    // SAFETY: `task` is non-moving; reload live worker if task migrated.
    unsafe { reload_live_worker(task, post) }
}

/// Helper for Rust-written child [`BexTask`] trampolines: executes `f(worker, args, arg_count, out)`
/// returning the live post-migration `*mut OSWorker`, and updates the pinned worker
/// register (`x21` / `r15`) before returning to `baml_rt_task_boot_trampoline`.
pub type RustTaskTrampolineFn = unsafe extern "C" fn(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker;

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
    // SAFETY: `bex2_rust_closure_trampoline` is a valid function pointer.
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
/// Protocol (matching `baml_cranelift`'s `push_anchor_segment` / `pop_anchor_segment`):
/// 1. Standard frame prologue (`[fp + 0] = caller_fp`, `[fp + 8] = caller_pc`,
///    `fp + 16 = caller_sp`) so compiled-caller capture matches `build_anchor_stub`.
/// 2. If `prev_head = worker.header.anchor_head` is non-null AND `prev_head.anchor_fp == 0`,
///    populates `prev_head.{anchor_sp, anchor_pc, anchor_fp}` with our compiled caller's
///    frame so STW GC walks the compiled caller if the Rust closure allocates or parks.
/// 3. Pushes a closed sentinel [`bex2_abi::AnchorSegment`] with `stop_fp = fp` and
///    `anchor_fp = fp` (`== stop_fp`, non-zero) so:
///    - `walk_compiled_segment` skips our Rust frames in 0 iterations (`fp == stop_fp`), and
///    - any re-entrant compiled BAML callback invoked from inside the Rust closure sees
///      `prev_head.anchor_fp != 0` and does NOT overwrite our sentinel with Rust frames.
/// 4. On return from `dispatch_rust_closure_trampoline`, pops the sentinel from the live
///    post-migration `*mut OSWorker`, clears `prev_head`'s anchor fields if step 2 wrote
///    them, and updates the pinned worker register (`x21` / `r15`) iff entered with
///    `pinned == entry_worker` (preserving callee-saved `x21` / `r15` for external callers).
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
        //   [sp, #40]     = wrote_prev (0 or 1)
        //   [sp, #48]     = entry_x21
        //   [sp, #56]     = entry_worker (x0)
        "sub sp, sp, #64",
        "stp x21, x0, [sp, #48]",
        "ldr x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "mov x10, xzr",
        // If prev_head != 0 && prev_head.anchor_fp == 0, record compiled caller frame.
        "cbz x9, 1f",
        "ldr x11, [x9, #{SEG_FP_OFF}]",
        "cbnz x11, 1f",
        "add x11, x29, #16",
        "ldp x12, x13, [x29, #0]",
        "str x11, [x9, #{SEG_SP_OFF}]",
        "str x13, [x9, #{SEG_PC_OFF}]",
        "str x12, [x9, #{SEG_FP_OFF}]",
        "mov x10, #1",
        "1:",
        "str x10, [sp, #40]",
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
        // Pop sentinel from live post-migration worker (x0) and clear prev_head if we wrote it.
        "ldr x9,  [sp, #{SEG_PREV_OFF}]",
        "str x9,  [x0, #{ANCHOR_HEAD_OFF}]",
        "ldr x10, [sp, #40]",
        "cbz x10, 2f",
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
        //   [rsp + 40]    = wrote_prev (0 or 1)
        //   [rsp + 48]    = entry_r15
        //   [rsp + 56]    = entry_worker (rdi)
        "sub rsp, 64",
        "mov [rsp + 48], r15",
        "mov [rsp + 56], rdi",
        "mov rax, [rdi + {ANCHOR_HEAD_OFF}]",
        "xor r10d, r10d",
        // If prev_head != 0 && prev_head.anchor_fp == 0, record compiled caller frame.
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
        "mov [rsp + 40], r10",
        // Push closed sentinel AnchorSegment S1 (anchor_fp = stop_fp = rbp).
        "mov [rsp + {SEG_PREV_OFF}], rax",
        "mov [rsp + {SEG_STOP_FP_OFF}], rbp",
        "mov qword ptr [rsp + {SEG_SP_OFF}], 0",
        "mov qword ptr [rsp + {SEG_PC_OFF}], 0",
        "mov [rsp + {SEG_FP_OFF}], rbp",
        "mov [rdi + {ANCHOR_HEAD_OFF}], rsp",
        // Dispatch to Rust closure (returns live post-migration *mut OSWorker in rax).
        "call {dispatch}",
        // Pop sentinel from live post-migration worker (rax) and clear prev_head if we wrote it.
        "mov r10, [rsp + {SEG_PREV_OFF}]",
        "mov [rax + {ANCHOR_HEAD_OFF}], r10",
        "cmp qword ptr [rsp + 40], 0",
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
    let _ = unsafe {
        dispatch_rust_closure_trampoline(worker.cast::<OSWorker>(), args, arg_count, out)
    };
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
