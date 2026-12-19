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
                        unsafe { self.wait_static_outside_task(worker) };
                    }
                    return worker;
                }
                StaticBegin::Run => {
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
    let _ = unsafe { baml_rt_program_init_once_rust(worker, init_fn) };
}

pub unsafe fn ensure_package_initialized<'a, F>(
    mut worker: *mut OSWorker,
    pkg_id: u32,
    resolve: &F,
) -> *mut OSWorker
where
    F: Fn(u32) -> DynamicPackageDesc<'a>,
{
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };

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

            if let Some(init_fn) = desc.init_fn {
                worker = unsafe { call_program_init_in_task(worker, init_fn) };
                worker = unsafe { reload_live_worker(task, worker) };
            }

            unsafe {
                baml_rt_pkg_init_end(worker.cast::<OSWorkerHeader>(), desc.pkg_id);
            }
            worker
        }
        other => unreachable!("unexpected baml_rt_pkg_init_begin status {other}"),
    }
}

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
            "ldr x9, [x0, #{ANCHOR_HEAD_OFF}]",
            "str x9, [sp, #16]",
            "str x29, [sp, #24]",
            "stp xzr, xzr, [sp, #32]",
            "str x29, [sp, #48]",
            "add x9, sp, #16",
            "str x9, [x0, #{ANCHOR_HEAD_OFF}]",
            "bl {rust_impl}",
            "mov x21, x0",
            "ldr x9, [sp, #16]",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #64",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            rust_impl = sym root_init_and_run_rust,
        );
    }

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
            "mov r10, [rsp + 0]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "add rsp, 48",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            rust_impl = sym root_init_and_run_rust,
        );
    }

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
    let init_fn: ProgramInitFn = unsafe { std::mem::transmute(init_fn_as_args) };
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
    let _ = unsafe { root_init_and_run_rust(worker.cast::<OSWorker>(), args, arg_count, out) };
}

pub unsafe fn task_program_init_once(
    worker: *mut OSWorker,
    init_fn: ProgramInitFn,
) -> *mut OSWorker {
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    #[cfg(target_arch = "aarch64")]
    let post = unsafe {
        aarch64_bridges::bridge_program_init_once(worker.cast::<OSWorkerHeader>(), Some(init_fn))
    };
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    let post = unsafe {
        x86_64_sysv_bridges::bridge_program_init_once(
            worker.cast::<OSWorkerHeader>(),
            Some(init_fn),
        )
    };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let post = unsafe {
        baml_rt_program_init_once_rust(worker.cast::<OSWorkerHeader>(), Some(init_fn))
            .cast::<OSWorker>()
    };
    unsafe { reload_live_worker(task, post) }
}

pub unsafe fn task_await_future(
    worker: *mut OSWorker,
    future: Value,
    shielded: bool,
) -> (*mut OSWorker, Value) {
    #[cfg(target_arch = "aarch64")]
    {
        let mut res = Value::NULL;
        let (hdr, pay) = value_to_parts(future);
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

pub unsafe fn task_sleep_ns(worker: *mut OSWorker, delay_ns: i64, shielded: bool) -> *mut OSWorker {
    #[cfg(target_arch = "aarch64")]
    {
        let (hdr, pay) = value_to_parts(Value::int(delay_ns));
        unsafe { aarch64_bridges::bridge_sleep(worker, hdr, pay, usize::from(shielded)) }
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        let (hdr, pay) = value_to_parts(Value::int(delay_ns));
        unsafe { x86_64_sysv_bridges::bridge_sleep(worker, hdr, pay, usize::from(shielded)) }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let _ = (delay_ns, shielded);
        worker
    }
}

pub unsafe fn task_yield(worker: *mut OSWorker) -> *mut OSWorker {
    #[cfg(target_arch = "aarch64")]
    {
        unsafe { aarch64_bridges::bridge_yield(worker) }
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        unsafe { x86_64_sysv_bridges::bridge_yield(worker) }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        worker
    }
}

pub unsafe fn task_io_wait(
    worker: *mut OSWorker,
    op_ptr: usize,
    shielded_flag: usize,
) -> *mut OSWorker {
    #[cfg(target_arch = "aarch64")]
    {
        unsafe { aarch64_bridges::bridge_io_wait(worker, op_ptr, shielded_flag) }
    }
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    {
        unsafe { x86_64_sysv_bridges::bridge_io_wait(worker, op_ptr, shielded_flag) }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let _ = (op_ptr, shielded_flag);
        worker
    }
}

pub unsafe fn task_spawn_simple(worker: *mut OSWorker, body: Value) -> (*mut OSWorker, Value) {
    let mut future = Value::NULL;
    let (hdr, pay) = bex2_abi::value_to_parts(body);
    unsafe { crate::baml_rt_spawn_closure(worker, hdr, pay, &raw mut future) };
    (worker, future)
}

pub unsafe fn call_program_init_in_task(
    worker: *mut OSWorker,
    init_fn: ProgramInitFn,
) -> *mut OSWorker {
    let task = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    #[cfg(target_arch = "aarch64")]
    let post = unsafe { aarch64_bridges::bridge_call_program_init(worker, init_fn) };
    #[cfg(all(target_arch = "x86_64", not(windows)))]
    let post = unsafe { x86_64_sysv_bridges::bridge_call_program_init(worker, init_fn) };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let post = {
        unsafe { init_fn(worker.cast::<c_void>()) };
        worker
    };
    unsafe { reload_live_worker(task, post) }
}

pub fn alloc_rust_task_closure(
    worker: &mut OSWorker,
    target: RustTaskTrampolineFn,
    captures: &[Value],
) -> Value {
    let mut all_caps = Vec::with_capacity(1 + captures.len());
    all_caps.push(Value::int(target as usize as i64));
    all_caps.extend_from_slice(captures);
    let entry = unsafe {
        EntryPoint::from_ptr(
            NonNull::new(baml_rt_rust_closure_trampoline as *const () as *mut u8)
                .expect("non-null trampoline fn ptr"),
        )
    };
    unsafe { worker.alloc_closure_from_values(entry, None, CalleeLayout::EMPTY, &[], &all_caps) }
}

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
        "stp x29, x30, [sp, #-16]!",
        "mov x29, sp",
        "sub sp, sp, #64",
        "stp x21, x0, [sp, #48]",
        "ldr x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "mov w10, wzr",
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
        "str x9,  [sp, #{SEG_PREV_OFF}]",
        "str x29, [sp, #{SEG_STOP_FP_OFF}]",
        "str xzr, [sp, #{SEG_SP_OFF}]",
        "str xzr, [sp, #{SEG_PC_OFF}]",
        "str x29, [sp, #{SEG_FP_OFF}]",
        "mov x9, sp",
        "str x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "bl {dispatch}",
        "ldr x9,  [sp, #{SEG_PREV_OFF}]",
        "str x9,  [x0, #{ANCHOR_HEAD_OFF}]",
        "cbz x9, 2f",
        "ldr w11, [sp, #44]",
        "str w11, [x0, #{RUST_DEPTH_OFF}]",
        "ldr w10, [sp, #40]",
        "cbz w10, 2f",
        "str xzr, [x9, #{SEG_SP_OFF}]",
        "str xzr, [x9, #{SEG_PC_OFF}]",
        "str xzr, [x9, #{SEG_FP_OFF}]",
        "2:",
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
        "push rbp",
        "mov rbp, rsp",
        "sub rsp, 64",
        "mov [rsp + 48], r15",
        "mov [rsp + 56], rdi",
        "mov rax, [rdi + {ANCHOR_HEAD_OFF}]",
        "xor r10d, r10d",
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
        "mov [rsp + {SEG_PREV_OFF}], rax",
        "mov [rsp + {SEG_STOP_FP_OFF}], rbp",
        "mov qword ptr [rsp + {SEG_SP_OFF}], 0",
        "mov qword ptr [rsp + {SEG_PC_OFF}], 0",
        "mov [rsp + {SEG_FP_OFF}], rbp",
        "mov [rdi + {ANCHOR_HEAD_OFF}], rsp",
        "call {dispatch}",
        "mov r10, [rsp + {SEG_PREV_OFF}]",
        "mov [rax + {ANCHOR_HEAD_OFF}], r10",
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
