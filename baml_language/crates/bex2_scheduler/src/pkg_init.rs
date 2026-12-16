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
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::ThreadId,
};

use bex2_abi::{OSWorker, OSWorkerHeader, ProgramInitFn, RtPanic};
use bex2_heap::RootVisitor;
use bex2_heap_types::{FUTURE_ERROR, FUTURE_READY, Value};

use crate::{
    future::{future_settle, value_as_future},
    scheduler::Scheduler,
    task::{BexTask, BexTaskRef, BexTaskSlab},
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
        /// Owning [`BexTaskRef`] (`(task_ptr, generation)` — ABA-safe and migration-safe).
        /// [`BexTaskRef::NONE`] only when started on a raw OS thread outside any `BexTask`.
        owner_task: BexTaskRef,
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
                                owner_task: unsafe { BexTaskRef::from_raw(root_task) },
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
                        prealloc_future = Some(worker.alloc_future_val(0));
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
        let current_ref = unsafe { BexTaskRef::from_raw(current_task) };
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
                                owner_task: current_ref,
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
                        if is_same_init_owner(owner_task, owner_thread, current_ref) {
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
                    let future_val = unsafe { (&mut *worker).alloc_future_val(0) };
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

        let current_ref =
            unsafe { BexTaskRef::from_raw((*worker).0.ext.current_task.cast::<BexTask>()) };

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
                    if is_same_init_owner(owner_task, owner_thread, current_ref) {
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
    owner_task: BexTaskRef,
    owner_thread: ThreadId,
    current_task: BexTaskRef,
) -> bool {
    if !current_task.is_null() {
        owner_task == current_task
    } else {
        owner_task.is_null() && owner_thread == std::thread::current().id()
    }
}

// ============================================================================
// Public Rust & C-ABI Exports
// ============================================================================

/// Allocates a fresh dynamic package ID (`static_pkg_count + idx`) in `Uninit` state
/// on `scheduler`'s per-[`bex2_abi::Runtime`] [`PackageInitTable`].
pub fn allocate_dynamic_package_id(scheduler: &Scheduler, has_own_init: bool) -> u32 {
    scheduler.pkg_init.allocate_dynamic_package_id(has_own_init)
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

/// Helper for Rust-written child [`BexTask`] trampolines: executes `f(worker, args, arg_count, out)`
/// returning the live post-migration `*mut OSWorker`, and updates the pinned worker
/// register (`x21` / `r15`) before returning to `baml_rt_task_boot_trampoline`.
pub type RustTaskTrampolineFn = unsafe extern "C" fn(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker;

#[cfg(not(stackless))]
#[path = "pkg_init_stackful.rs"]
mod stackful;

#[cfg(not(stackless))]
pub use stackful::*;

#[cfg(stackless)]
mod stackful {
    use bex2_abi::{OSWorker, RtPanic};

    use super::PackageInitTable;

    impl PackageInitTable {
        /// The stackless model never blocks the host: a caller outside any task
        /// that finds static init still running gets an error instead.
        #[allow(clippy::unused_self)]
        pub(super) unsafe fn wait_static_outside_task(&self, worker: *mut OSWorker) {
            let worker_ref = unsafe { &mut *worker };
            worker_ref.throw_panic(RtPanic::UserPanic(
                "program initialization is still running",
            ));
        }
    }
}
