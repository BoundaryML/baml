//! - Runs once per `Runtime`, zero-lock fast path, waiters on other OS threads,
//!   failure propagation & STW Cheney GC rooting
//! - Re-entry detection on targets that run static `$init` inline
#![cfg(not(stackless))]
#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_abi::value_layout;
use bex2_abi::{OSWorker, Runtime};
use bex2_heap::{StackMaps, read_string_str};
use bex2_heap_types::Value;
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_heap_types::{ClosureObject, ObjectLayout, SharedStr};
use bex2_scheduler::Scheduler;
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_scheduler_test_support::{
    alloc_rust_task_closure, task_await_future, task_sleep_ns, task_spawn_simple, task_yield,
};

fn read_baml_string(val: Value) -> Option<String> {
    unsafe { read_string_str(val) }.map(str::to_owned)
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn make_rust_task_closure(
    worker: &mut OSWorker,
    target: bex2_scheduler_test_support::RustTaskTrampolineFn,
    captures: &[Value],
) -> Value {
    alloc_rust_task_closure(worker, target, captures)
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
unsafe fn closure_capture(args: *const Value, idx: usize) -> Value {
    let clo_val = unsafe { *args };
    let clo = unsafe { clo_val.as_object().cast::<ClosureObject>().as_ref() };
    let cell = unsafe { clo.captures()[idx + 1].cell };
    unsafe { cell.as_ref() }.value.get_relaxed()
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn alloc_flattenable_slice(worker: &mut OSWorker, prefix_len: usize, needle: &str) -> Value {
    let mut full = "X".repeat(prefix_len);
    let offset = full.len();
    full.push_str(needle);
    full.push_str(&"Y".repeat(prefix_len));
    let shared = SharedStr::from(full.as_str());
    worker.alloc_string_slice_val(
        shared,
        u32::try_from(offset).unwrap(),
        u32::try_from(needle.len()).unwrap(),
        u32::try_from(needle.chars().count()).unwrap(),
    )
}

#[test]
fn static_program_init_once_guard_and_per_runtime_isolation() {
    static INIT_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn counting_init(worker: *mut c_void) {
        INIT_CALLS.fetch_add(1, Ordering::SeqCst);
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let msg = w.alloc_string_val("static-ready");
        w.set_global(0, msg);
    }

    unsafe extern "C" fn read_global(
        worker: *mut c_void,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let val = w.get_global(0);
        assert_eq!(read_baml_string(val).as_deref(), Some("static-ready"));
        unsafe { *out = Value::int(100) };
    }

    INIT_CALLS.store(0, Ordering::SeqCst);

    let runtime_a = Runtime::new(1, StackMaps::empty(), ptr::null());
    let mut worker_a = OSWorker::new(Arc::clone(&runtime_a));
    let scheduler_a = Scheduler::with_worker_count(Arc::clone(&runtime_a), 2);

    assert!(!scheduler_a.pkg_init.is_static_init_done());
    unsafe { scheduler_a.run_program_init_once(&mut worker_a, counting_init) };
    assert!(!worker_a.has_exception());
    assert!(scheduler_a.pkg_init.is_static_init_done());
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);

    unsafe { scheduler_a.run_program_init_once(&mut worker_a, counting_init) };
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);

    // A root task with init MUST hit the zero-lock fast path and NOT re-run `counting_init`.
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let res = unsafe {
            scheduler_a.run_root_task_with_init(
                &mut worker_a,
                Some(counting_init),
                read_global,
                ptr::null(),
                0,
            )
        };
        assert!(!worker_a.has_exception());
        assert_eq!(res.as_int(), Some(100));
        assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let _ = read_global;
    }

    let runtime_b = Runtime::new(1, StackMaps::empty(), ptr::null());
    let mut worker_b = OSWorker::new(Arc::clone(&runtime_b));
    let scheduler_b = Scheduler::with_worker_count(Arc::clone(&runtime_b), 2);
    assert!(!scheduler_b.pkg_init.is_static_init_done());

    unsafe { scheduler_b.run_program_init_once(&mut worker_b, counting_init) };
    assert!(!worker_b.has_exception());
    assert!(scheduler_b.pkg_init.is_static_init_done());
    assert_eq!(
        INIT_CALLS.load(Ordering::SeqCst),
        2,
        "second Runtime must run static init independently (zero process-global static)"
    );
    assert_eq!(
        read_baml_string(worker_b.get_global(0)).as_deref(),
        Some("static-ready")
    );

    scheduler_a.detach();
    scheduler_b.detach();
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn static_program_init_supports_spawn_await_sleep_and_worker_migration() {
    static CHILD_RAN: AtomicUsize = AtomicUsize::new(0);
    static INIT_RAN: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn child_task_body(
        mut worker: *mut OSWorker,
        args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let base = unsafe { closure_capture(args, 0) }.as_int().unwrap_or(0);
        worker = unsafe { task_sleep_ns(worker, 8_000_000, false) };
        worker = unsafe { task_yield(worker) };
        CHILD_RAN.fetch_add(1, Ordering::SeqCst);
        let msg = unsafe { (&mut *worker).alloc_string_val(&format!("child-{base}")) };
        unsafe { *out = msg };
        worker
    }

    unsafe extern "C" fn async_static_init(worker_raw: *mut c_void) {
        INIT_RAN.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();

        let clo1 =
            make_rust_task_closure(unsafe { &mut *worker }, child_task_body, &[Value::int(1)]);
        let (w1, f1) = unsafe { task_spawn_simple(worker, clo1) };
        worker = w1;
        unsafe { (&mut *worker).set_global(0, f1) };

        let clo2 =
            make_rust_task_closure(unsafe { &mut *worker }, child_task_body, &[Value::int(2)]);
        let (w2, f2) = unsafe { task_spawn_simple(worker, clo2) };
        worker = w2;
        unsafe { (&mut *worker).set_global(1, f2) };

        worker = unsafe { task_sleep_ns(worker, 5_000_000, false) };
        worker = unsafe { task_yield(worker) };

        let f1_live = unsafe { (&*worker).get_global(0) };
        let (w3, res1) = unsafe { task_await_future(worker, f1_live, false) };
        worker = w3;
        assert_eq!(read_baml_string(res1).as_deref(), Some("child-1"));

        let f2_live = unsafe { (&*worker).get_global(1) };
        let (w4, res2) = unsafe { task_await_future(worker, f2_live, false) };
        worker = w4;
        assert_eq!(read_baml_string(res2).as_deref(), Some("child-2"));

        let combined = unsafe { (&mut *worker).alloc_string_val("async-init-complete") };
        unsafe { (&mut *worker).set_global(2, combined) };
    }

    unsafe extern "C" fn verify_main(
        worker_raw: *mut c_void,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
        let worker = unsafe { &*worker_raw.cast::<OSWorker>() };
        assert_eq!(
            read_baml_string(worker.get_global(2)).as_deref(),
            Some("async-init-complete")
        );
        unsafe { *out = Value::int(42) };
    }

    CHILD_RAN.store(0, Ordering::SeqCst);
    INIT_RAN.store(0, Ordering::SeqCst);

    let runtime = Runtime::new(3, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 4);

    let result = unsafe {
        scheduler.run_root_task_with_init(
            &mut worker,
            Some(async_static_init),
            verify_main,
            ptr::null(),
            0,
        )
    };
    assert!(!worker.has_exception());
    assert_eq!(result.as_int(), Some(42));
    assert_eq!(INIT_RAN.load(Ordering::SeqCst), 1);
    assert_eq!(CHILD_RAN.load(Ordering::SeqCst), 2);
    assert!(scheduler.pkg_init.is_static_init_done());

    scheduler.detach();
}

/// Runs static init on `threads` OS threads that all arrive while `STARTED`-signalling
/// `init` is still running on `worker`, and passes each thread's worker to `check`.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn race_static_init(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    init: bex2_abi::ProgramInitFn,
    started: &'static std::sync::atomic::AtomicBool,
    threads: usize,
    check: fn(&mut OSWorker),
) {
    started.store(false, Ordering::SeqCst);
    let racers: Vec<_> = (0..threads)
        .map(|_| {
            let scheduler = Arc::clone(scheduler);
            let runtime = Arc::clone(worker.runtime());
            std::thread::spawn(move || {
                while !started.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                let mut worker = OSWorker::new(runtime);
                unsafe { scheduler.run_program_init_once(&mut worker, init) };
                check(&mut worker);
            })
        })
        .collect();
    unsafe { scheduler.run_program_init_once(worker, init) };
    check(worker);
    // Racers may still need this worker to stop for a collection.
    worker.in_native(|| {
        for racer in racers {
            racer.join().unwrap();
        }
    });
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn static_program_init_concurrent_waiters_and_failure_gc_rooting() {
    static SLOW_STATIC_CALLS: AtomicUsize = AtomicUsize::new(0);
    static FAIL_STATIC_CALLS: AtomicUsize = AtomicUsize::new(0);
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    unsafe extern "C" fn slow_static_init(worker_raw: *mut c_void) {
        SLOW_STATIC_CALLS.fetch_add(1, Ordering::SeqCst);
        STARTED.store(true, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        worker = unsafe { task_sleep_ns(worker, 20_000_000, false) };
        let val = unsafe { (&mut *worker).alloc_string_val("shared-static-global") };
        unsafe { (&mut *worker).set_global(0, val) };
    }

    fn check_initialized(worker: &mut OSWorker) {
        assert!(!worker.has_exception());
        assert_eq!(
            read_baml_string(worker.get_global(0)).as_deref(),
            Some("shared-static-global")
        );
    }

    unsafe extern "C" fn failing_static_init(worker_raw: *mut c_void) {
        FAIL_STATIC_CALLS.fetch_add(1, Ordering::SeqCst);
        STARTED.store(true, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        // Sleep so the other callers start waiting, then collect mid-init: the waiters
        // must reach safepoints for the collection to finish.
        worker = unsafe { task_sleep_ns(worker, 15_000_000, false) };
        unsafe { (&mut *worker).collect(0) };
        let w = unsafe { &mut *worker };
        let slice_err = alloc_flattenable_slice(w, 256, "static-boom-slice");
        let mark = w.root_mark();
        let r_err = w.push_root(slice_err);
        let ctx_val = w.alloc_string_val("static-boom-ctx");
        let cur_err = w.get_root(r_err);
        w.pop_roots_to(mark);
        w.set_exception_with_context(cur_err, ctx_val);
    }

    fn check_failed(worker: &mut OSWorker) {
        let (err_val, ctx_val) = worker
            .take_exception()
            .expect("every caller must observe static init failure");
        assert_eq!(
            unsafe { value_layout(err_val) },
            Some(ObjectLayout::StringSlice),
            "StringSliceObject stored in Failed must remain valid across GC flips"
        );
        assert_eq!(
            read_baml_string(err_val).as_deref(),
            Some("static-boom-slice")
        );
        assert_eq!(
            read_baml_string(ctx_val).as_deref(),
            Some("static-boom-ctx")
        );
    }

    for num_workers in [1usize, 4usize] {
        SLOW_STATIC_CALLS.store(0, Ordering::SeqCst);
        let runtime = Runtime::new(1, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&runtime));
        let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), num_workers);
        race_static_init(
            &scheduler,
            &mut worker,
            slow_static_init,
            &STARTED,
            4,
            check_initialized,
        );
        assert_eq!(
            SLOW_STATIC_CALLS.load(Ordering::SeqCst),
            1,
            "static init must run exactly once (workers={num_workers})"
        );
        assert!(scheduler.pkg_init.is_static_init_done());
        scheduler.detach();
    }

    FAIL_STATIC_CALLS.store(0, Ordering::SeqCst);
    let runtime = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 4);
    race_static_init(
        &scheduler,
        &mut worker,
        failing_static_init,
        &STARTED,
        3,
        check_failed,
    );

    // Force multiple Cheney GCs so `Failed { error, context }` MUST be GC-rooted and
    // its `StringSliceObject` flattened, then observe it from a later call.
    for _ in 0..4 {
        worker.collect(0);
    }
    unsafe { scheduler.run_program_init_once(&mut worker, failing_static_init) };
    check_failed(&mut worker);
    assert_eq!(FAIL_STATIC_CALLS.load(Ordering::SeqCst), 1);
    assert!(
        !scheduler.pkg_init.is_static_init_done(),
        "failed static init must NEVER set static_init_done"
    );
    scheduler.detach();
}

// 4. Re-entry While `$init` Runs Inline (Targets Without Stack Switching)
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
#[test]
fn static_program_init_reentry_is_a_cycle_error() {
    use std::sync::OnceLock;

    static INIT_CALLS: AtomicUsize = AtomicUsize::new(0);
    static SCHEDULER: OnceLock<Arc<Scheduler>> = OnceLock::new();

    unsafe extern "C" fn reentrant_init(worker_raw: *mut c_void) {
        INIT_CALLS.fetch_add(1, Ordering::SeqCst);
        let worker = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        // The error is left on the worker, so init itself fails with it.
        unsafe {
            SCHEDULER
                .get()
                .unwrap()
                .run_program_init_once(worker, reentrant_init);
        }
        assert!(worker.has_exception());
    }

    let runtime = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 2);
    assert!(SCHEDULER.set(Arc::clone(&scheduler)).is_ok());

    // The second call observes the cached failure without re-running init.
    for _ in 0..2 {
        unsafe { scheduler.run_program_init_once(&mut worker, reentrant_init) };
        let (err_val, ctx) = worker
            .take_exception()
            .expect("cycle error must be stored on worker");
        assert!(err_val.is_panic(), "cycle error must be a typed panic");
        assert!(!ctx.is_null(), "cycle error must attach non-null context");
        let msg_val = unsafe {
            (*bex2_abi::instance_slots_ptr(bex2_abi::value_as_raw_ptr(err_val))).get_relaxed()
        };
        assert_eq!(
            read_baml_string(msg_val).as_deref(),
            Some("cyclic static program initialization")
        );
    }
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);
    assert!(!scheduler.pkg_init.is_static_init_done());
    scheduler.detach();
}

/// The thread that ran static init must have left the scheduler before one that waited for
/// it may use it.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn a_thread_that_waited_for_static_init_can_run_a_call_at_once() {
    use std::sync::atomic::AtomicBool;

    static STARTED: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn init(worker: *mut c_void) {
        STARTED.store(true, Ordering::SeqCst);
        unsafe { task_sleep_ns(worker.cast(), 200_000, false) };
    }
    unsafe extern "C" fn call(
        _worker: *mut c_void,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
        unsafe { *out = Value::int(7) };
    }

    for _ in 0..500 {
        STARTED.store(false, Ordering::SeqCst);
        let runtime = Runtime::new(0, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&runtime));
        let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 4);
        let waiter = {
            let scheduler = Arc::clone(&scheduler);
            std::thread::spawn(move || {
                while !STARTED.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                let mut worker = OSWorker::new(runtime);
                let result = unsafe {
                    scheduler.run_root_task_with_init(&mut worker, Some(init), call, ptr::null(), 0)
                };
                result.as_int()
            })
        };
        unsafe { scheduler.run_program_init_once(&mut worker, init) };
        assert_eq!(worker.in_native(|| waiter.join()).unwrap(), Some(7));
        scheduler.detach();
    }
}
