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

pub const PKG_INIT_SKIP: u8 = 0;

pub const PKG_INIT_RUN: u8 = 1;

pub const PKG_INIT_WAIT: u8 = 2;

pub const PKG_INIT_ERROR: u8 = 3;

#[derive(Debug, Clone, Copy)]
pub enum PackageInitState {
    Uninit,
    Initializing {
        owner_task: BexTaskRef,
        owner_thread: ThreadId,
        has_own_init: bool,
        future: Value,
    },
    Done,
    Failed {
        error: Value,
        context: Value,
    },
}

unsafe impl Send for PackageInitState {}
unsafe impl Sync for PackageInitState {}

#[derive(Debug, Clone, Copy)]
pub struct DynamicPackageSlot {
    pub default_has_own_init: bool,
    pub state: PackageInitState,
}

struct PackageInitInner {
    static_state: PackageInitState,
    dynamic_entries: Vec<DynamicPackageSlot>,
}

pub struct PackageInitTable {
    static_init_done: AtomicBool,
    static_pkg_count: AtomicU32,
    state: Mutex<PackageInitInner>,
}

unsafe impl Send for PackageInitTable {}
unsafe impl Sync for PackageInitTable {}

impl PackageInitTable {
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

    #[inline]
    pub fn is_static_init_done(&self) -> bool {
        self.static_init_done.load(Ordering::Acquire)
    }

    #[inline]
    pub fn static_pkg_count(&self) -> u32 {
        self.static_pkg_count.load(Ordering::Acquire)
    }

    pub fn set_static_pkg_count(&self, count: u32) {
        let guard = self.state.lock().unwrap();
        debug_assert!(
            guard.dynamic_entries.is_empty(),
            "set_static_pkg_count called after dynamic packages were already allocated"
        );
        self.static_pkg_count.store(count, Ordering::Release);
        drop(guard);
    }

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

    pub fn dynamic_package_count(&self) -> usize {
        self.state.lock().unwrap().dynamic_entries.len()
    }

    pub unsafe fn visit_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        let mut guard = self.state.lock().unwrap();
        unsafe { visit_init_state(&mut guard.static_state, visitor) };
        for slot in &mut guard.dynamic_entries {
            unsafe { visit_init_state(&mut slot.state, visitor) };
        }
    }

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

pub fn allocate_dynamic_package_id(scheduler: &Scheduler, has_own_init: bool) -> u32 {
    scheduler.pkg_init.allocate_dynamic_package_id(has_own_init)
}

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

#[derive(Clone, Copy)]
pub struct DynamicPackageDesc<'a> {
    pub pkg_id: u32,
    pub has_own_init: bool,
    pub dependencies: &'a [u32],
    pub init_fn: Option<ProgramInitFn>,
}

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
        #[allow(clippy::unused_self)]
        pub(super) unsafe fn wait_static_outside_task(&self, worker: *mut OSWorker) {
            let worker_ref = unsafe { &mut *worker };
            worker_ref.throw_panic(RtPanic::UserPanic(
                "program initialization is still running",
            ));
        }
    }
}
