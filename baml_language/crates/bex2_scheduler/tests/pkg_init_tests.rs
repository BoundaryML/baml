//! Tests for the per-`Runtime` static `baml_program_init` once-guard:
//! - Runs once per `Runtime`, zero-lock fast path, concurrent waiter awakening
//!   (without blocking an `OSWorker`), failure propagation & STW Cheney GC rooting
//!   (including `StringSliceObject` flattening)
//! - Async suspension (`spawn`, `await`, `sleep`, `yield`) and cross-`OSWorker` migration
//!   inside static `$init`
//! - Cycle detection by owning `BexTask`, across `OSWorker` migration

// These exercise the native stack-switching scheduler.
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

use bex2_abi::{OSWorker, Runtime, value_layout};
use bex2_heap::{StackMaps, read_string_str};
use bex2_heap_types::{ClosureObject, ObjectLayout, SharedStr, Value};
use bex2_scheduler::{
    Scheduler, alloc_rust_task_closure, task_await_future, task_program_init_once, task_sleep_ns,
    task_spawn_simple, task_yield,
};

/// Reads any BAML string `Value` (`SMALL_STRING`, `STRING`, or `STRING_SLICE`) into a Rust `String`.
fn read_baml_string(val: Value) -> Option<String> {
    unsafe { read_string_str(val) }.map(str::to_owned)
}

/// Allocates a migration-safe `ClosureObject` backed by `target` with `captures`.
fn make_rust_task_closure(
    worker: &mut OSWorker,
    target: bex2_scheduler::RustTaskTrampolineFn,
    captures: &[Value],
) -> Value {
    alloc_rust_task_closure(worker, target, captures)
}

/// Reads user capture slot `idx` (stored at `captures[idx + 1]`) from the
/// `ClosureObject` passed as `args[0]`.
unsafe fn closure_capture(args: *const Value, idx: usize) -> Value {
    let clo_val = unsafe { *args };
    let clo = unsafe { clo_val.as_object().cast::<ClosureObject>().as_ref() };
    let cell = unsafe { clo.captures()[idx + 1].cell };
    unsafe { cell.as_ref() }.value.get_relaxed()
}

/// Allocates a `StringSliceObject` owning a `SharedStr` slice covering `needle`.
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

// ============================================================================
// 1. Static `baml_program_init` Once-Guard & Per-Runtime Isolation
// ============================================================================

#[test]
fn static_program_init_once_guard_and_per_runtime_isolation() {
    static INIT_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn counting_init(worker: *mut c_void) {
        INIT_CALLS.fetch_add(1, Ordering::SeqCst);
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let msg = w.alloc_string_val("static-ready");
        w.set_global(0, msg);
    }

    unsafe extern "C" fn read_global_and_reinit(
        worker: *mut c_void,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
        // Calling `task_program_init_once` (via `baml_rt_program_init_once` naked shim)
        // again inside `baml_main` MUST hit the zero-lock fast path and NOT re-run `counting_init`.
        let w_live = unsafe { task_program_init_once(worker.cast::<OSWorker>(), counting_init) };
        let w = unsafe { &mut *w_live };
        let val = w.get_global(0);
        assert_eq!(read_baml_string(val).as_deref(), Some("static-ready"));
        unsafe { *out = Value::int(100) };
    }

    INIT_CALLS.store(0, Ordering::SeqCst);

    // Runtime A: multiple calls run `counting_init` exactly once.
    let runtime_a = Runtime::new(1, StackMaps::empty(), ptr::null());
    let mut worker_a = OSWorker::new(Arc::clone(&runtime_a));
    let scheduler_a = Scheduler::with_worker_count(Arc::clone(&runtime_a), 2);

    assert!(!scheduler_a.pkg_init.is_static_init_done());
    unsafe { scheduler_a.run_program_init_once(&mut worker_a, counting_init) };
    assert!(!worker_a.has_exception());
    assert!(scheduler_a.pkg_init.is_static_init_done());
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);

    // Calling again on the same Runtime is a 0-lock no-op.
    unsafe { scheduler_a.run_program_init_once(&mut worker_a, counting_init) };
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);

    // Running root task with init re-verifies fast path inside BexTask.
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let res = unsafe {
            scheduler_a.run_root_task_with_init(
                &mut worker_a,
                Some(counting_init),
                read_global_and_reinit,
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
        let _ = read_global_and_reinit;
    }

    // Runtime B (completely separate Runtime in the same process): MUST run its own
    // static init independently, proving ZERO `.bss` process-global static sharing!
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

// ============================================================================
// 2. Async Suspension (spawn, await, sleep, yield) & Cross-OSWorker Migration Inside `$init`
// ============================================================================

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
        // Sleep 8ms and yield to exercise timer heap + cross-OSWorker migration.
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

        // 1. Spawn two child BexTasks from inside static `$init`!
        let clo1 =
            make_rust_task_closure(unsafe { &mut *worker }, child_task_body, &[Value::int(1)]);
        let (w1, f1) = unsafe { task_spawn_simple(worker, clo1) };
        worker = w1;
        // Root `f1` in global slot 0 across the second spawn (in case GC runs!).
        unsafe { (&mut *worker).set_global(0, f1) };

        let clo2 =
            make_rust_task_closure(unsafe { &mut *worker }, child_task_body, &[Value::int(2)]);
        let (w2, f2) = unsafe { task_spawn_simple(worker, clo2) };
        worker = w2;
        unsafe { (&mut *worker).set_global(1, f2) };

        // 2. Sleep and yield inside `$init` itself!
        worker = unsafe { task_sleep_ns(worker, 5_000_000, false) };
        worker = unsafe { task_yield(worker) };

        // 3. Await both spawned child futures (reloading from GC-rooted globals).
        let f1_live = unsafe { (&*worker).get_global(0) };
        let (w3, res1) = unsafe { task_await_future(worker, f1_live, false) };
        worker = w3;
        assert_eq!(read_baml_string(res1).as_deref(), Some("child-1"));

        let f2_live = unsafe { (&*worker).get_global(1) };
        let (w4, res2) = unsafe { task_await_future(worker, f2_live, false) };
        worker = w4;
        assert_eq!(read_baml_string(res2).as_deref(), Some("child-2"));

        // 4. Publish combined result in global slot 2.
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

// ============================================================================
// 3. Concurrent Static `baml_program_init` Waiters & Failure Propagation
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn static_program_init_concurrent_waiters_and_failure_gc_rooting() {
    static SLOW_STATIC_CALLS: AtomicUsize = AtomicUsize::new(0);
    static FAIL_STATIC_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn slow_static_init(worker_raw: *mut c_void) {
        SLOW_STATIC_CALLS.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        worker = unsafe { task_sleep_ns(worker, 20_000_000, false) };
        let val = unsafe { (&mut *worker).alloc_string_val("shared-static-global") };
        unsafe { (&mut *worker).set_global(0, val) };
    }

    unsafe extern "C" fn static_racer_task(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        // Exercises the naked `aarch64` `baml_rt_program_init_once` shim and verifies
        // that `x21` (returned via `task_program_init_once`) reflects post-migration worker!
        worker = unsafe { task_program_init_once(worker, slow_static_init) };
        assert!(!unsafe { (*worker).has_exception() });
        let g = unsafe { (&*worker).get_global(0) };
        assert_eq!(read_baml_string(g).as_deref(), Some("shared-static-global"));
        unsafe { *out = Value::int(7) };
        worker
    }

    unsafe extern "C" fn spawn_static_racers_root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for i in 0..4usize {
            let clo = make_rust_task_closure(unsafe { &mut *worker }, static_racer_task, &[]);
            let (w_next, future) = unsafe { task_spawn_simple(worker, clo) };
            worker = w_next;
            unsafe { (&mut *worker).set_global(1 + i, future) };
        }
        let mut sum = 0i64;
        for i in 0..4usize {
            let future = unsafe { (&*worker).get_global(1 + i) };
            let (w_next, res) = unsafe { task_await_future(worker, future, false) };
            worker = w_next;
            assert!(!unsafe { (*worker).has_exception() });
            sum += res.as_int().unwrap_or(0);
        }
        unsafe { *out = Value::int(sum) };
        worker
    }

    unsafe extern "C" fn failing_static_init(worker_raw: *mut c_void) {
        FAIL_STATIC_CALLS.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        // Sleep so concurrent waiters park, then collect mid-init so the pending
        // `Initializing.future` they wait on is relocated by STW Cheney GC.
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

    unsafe extern "C" fn failing_static_waiter(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        worker = unsafe { task_program_init_once(worker, failing_static_init) };
        let exc = unsafe { (&mut *worker).take_exception() };
        let (err_val, ctx_val) = exc.expect("waiter must observe static init failure");
        assert_eq!(
            read_baml_string(err_val).as_deref(),
            Some("static-boom-slice")
        );
        assert_eq!(
            read_baml_string(ctx_val).as_deref(),
            Some("static-boom-ctx")
        );
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn test_static_failure_root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for i in 0..3usize {
            let clo = make_rust_task_closure(unsafe { &mut *worker }, failing_static_waiter, &[]);
            let (w_next, future) = unsafe { task_spawn_simple(worker, clo) };
            worker = w_next;
            unsafe { (&mut *worker).set_global(i, future) };
        }
        for i in 0..3usize {
            let future = unsafe { (&*worker).get_global(i) };
            let (w_next, res) = unsafe { task_await_future(worker, future, false) };
            worker = w_next;
            assert_eq!(res.as_int(), Some(1));
        }

        // Force multiple Cheney GCs so `Failed { error, context }` MUST be GC-rooted and
        // its `StringSliceObject` flattened!
        for _ in 0..4 {
            unsafe { (&mut *worker).collect(0) };
        }

        // Subsequent caller MUST immediately observe the GC-forwarded + flattened error!
        worker = unsafe { task_program_init_once(worker, failing_static_init) };
        let (err_val, ctx_val) = unsafe { (&mut *worker).take_exception() }
            .expect("subsequent caller must observe cached static Failed state");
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
        unsafe { *out = Value::int(99) };
        worker
    }

    // One OSWorker proves waiters never block it; four race for real.
    for num_workers in [1usize, 4usize] {
        SLOW_STATIC_CALLS.store(0, Ordering::SeqCst);
        let runtime = Runtime::new(5, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&runtime));
        let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), num_workers);
        let res = unsafe {
            scheduler.run_rust_root_task(&mut worker, spawn_static_racers_root, ptr::null(), 0)
        };
        assert!(!worker.has_exception());
        assert_eq!(res.as_int(), Some(28));
        assert_eq!(
            SLOW_STATIC_CALLS.load(Ordering::SeqCst),
            1,
            "static init must run exactly once (workers={num_workers})"
        );
        assert!(scheduler.pkg_init.is_static_init_done());
        scheduler.detach();
    }

    // Now test static init failure with a flattenable `StringSliceObject` error + context!
    FAIL_STATIC_CALLS.store(0, Ordering::SeqCst);
    let runtime2 = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker2 = OSWorker::new(Arc::clone(&runtime2));
    let scheduler2 = Scheduler::with_worker_count(Arc::clone(&runtime2), 4);
    let res2 = unsafe {
        scheduler2.run_rust_root_task(&mut worker2, test_static_failure_root, ptr::null(), 0)
    };
    assert!(!worker2.has_exception());
    assert_eq!(res2.as_int(), Some(99));
    assert_eq!(FAIL_STATIC_CALLS.load(Ordering::SeqCst), 1);
    assert!(
        !scheduler2.pkg_init.is_static_init_done(),
        "failed static init must NEVER set static_init_done"
    );
    scheduler2.detach();
}

// ============================================================================
// 4. Cycle Detection by Owning `BexTask`, Across `OSWorker` Migration
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn static_program_init_reentry_after_migration_is_a_cycle_error() {
    static INIT_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn busy_spinner(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for _ in 0..8 {
            worker = unsafe { task_yield(worker) };
        }
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn reentrant_init(worker_raw: *mut c_void) {
        INIT_CALLS.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        let start_task = unsafe { (*worker).0.ext.current_task };

        // Give this BexTask the chance to migrate to another OSWorker.
        for i in 0..4usize {
            let clo = make_rust_task_closure(unsafe { &mut *worker }, busy_spinner, &[]);
            let (w_next, future) = unsafe { task_spawn_simple(worker, clo) };
            worker = w_next;
            unsafe { (&mut *worker).set_global(i, future) };
        }
        for _ in 0..16 {
            worker = unsafe { task_sleep_ns(worker, 1_000_000, false) };
            worker = unsafe { task_yield(worker) };
        }
        for i in 0..4usize {
            let future = unsafe { (&*worker).get_global(i) };
            let (w_next, _) = unsafe { task_await_future(worker, future, false) };
            worker = w_next;
        }
        assert_eq!(unsafe { (*worker).0.ext.current_task }, start_task);

        // Re-entry on the owning BexTask must raise instead of waiting on itself.
        // The error is left on the worker, so init itself fails with it.
        worker = unsafe { task_program_init_once(worker, reentrant_init) };
        assert!(unsafe { (*worker).has_exception() });
    }

    fn assert_cycle_error(worker: &mut OSWorker) {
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

    unsafe extern "C" fn cycle_root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        // The second call observes the cached failure without re-running init.
        for _ in 0..2 {
            worker = unsafe { task_program_init_once(worker, reentrant_init) };
            assert_cycle_error(unsafe { &mut *worker });
        }
        unsafe { *out = Value::int(55) };
        worker
    }

    INIT_CALLS.store(0, Ordering::SeqCst);
    let runtime = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 4);
    let res = unsafe { scheduler.run_rust_root_task(&mut worker, cycle_root, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(55));
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);
    assert!(!scheduler.pkg_init.is_static_init_done());
    scheduler.detach();
}
