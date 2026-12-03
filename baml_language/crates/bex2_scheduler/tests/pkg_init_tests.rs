//! Comprehensive unit & stress tests for Phase 3 Track B:
//! - Tier-1 per-`Runtime` static `baml_program_init` once-guard (zero `.bss` sharing,
//!   zero-lock fast path, concurrent waiter awakening, failure propagation & GC rooting)
//! - Async suspension (`spawn`, `await`, `sleep`, `yield`) and cross-`OSWorker` migration
//!   inside static `$init`
//! - Tier-2 dynamic loading / grafting `PackageInitTable`:
//!   - Dynamic diamond dependency (`app -> {left, right} -> shared`) + 0-cost static dep short-circuit
//!   - Concurrent `BexTask`s racing on suspended dynamic package init (`PKG_INIT_WAIT` without blocking `OSWorker`)
//!   - Cross-`OSWorker` migration cycle detection (`owner_task: *mut BexTask`)
//!   - Legal prelude passthrough cycles (`pkg_0 <-> pkg_1` with `has_own_init = false`)
//!   - Failure propagation & STW Cheney GC rooting (including `StringSliceObject` flattening)

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
};

use bex2_heap::{OSWorker, Runtime, StackMaps};
use bex2_heap_types::{
    object::{
        ClosureObject, ExternalStringObject, OSWorkerHeader, StringObject, StringSliceObject,
    },
    value::{Value, atomic_load_value_relaxed, tag},
};
use bex2_scheduler::{
    BexTask, DynamicPackageDesc, PKG_INIT_ERROR, PKG_INIT_RUN, PKG_INIT_SKIP, PKG_INIT_WAIT,
    Scheduler, allocate_dynamic_package_id, baml_rt_pkg_init_begin, baml_rt_pkg_init_end,
    bex2_rust_closure_trampoline, ensure_package_initialized, task_await_future,
    task_program_init_once, task_sleep_ns, task_spawn_simple, task_yield,
};

/// Reads any BAML string `Value` (`STRING`, `STRING_SLICE`, or `EXTERNAL_STRING`) into a Rust `String`.
fn read_baml_string(val: Value) -> Option<String> {
    match val.type_id() {
        tag::STRING => {
            let ptr = val.as_ptr_unchecked().cast::<StringObject>();
            if ptr.is_null() {
                return None;
            }
            let len = unsafe { (*ptr).byte_len };
            let bytes = unsafe { std::slice::from_raw_parts(StringObject::data_ptr(ptr), len) };
            std::str::from_utf8(bytes).ok().map(str::to_owned)
        }
        tag::STRING_SLICE => {
            let ptr = val.as_ptr_unchecked().cast::<StringSliceObject>();
            if ptr.is_null() {
                return None;
            }
            let parent = unsafe { (*ptr).parent };
            if parent.is_null() {
                return None;
            }
            let offset = unsafe { (*ptr).byte_offset };
            let len = unsafe { (*ptr).byte_len };
            let bytes = unsafe {
                std::slice::from_raw_parts(StringObject::data_ptr(parent).add(offset), len)
            };
            std::str::from_utf8(bytes).ok().map(str::to_owned)
        }
        tag::EXTERNAL_STRING => {
            let ptr = val.as_ptr_unchecked().cast::<ExternalStringObject>();
            if ptr.is_null() {
                return None;
            }
            let len = unsafe { (*ptr).byte_len };
            let data = unsafe { (*ptr).data_ptr };
            if len == 0 || data.is_null() {
                return Some(String::new());
            }
            let bytes = unsafe { std::slice::from_raw_parts(data, len) };
            std::str::from_utf8(bytes).ok().map(str::to_owned)
        }
        _ => None,
    }
}

/// Allocates a migration-safe `ClosureObject` backed by `target` with `captures`.
fn make_rust_task_closure(
    worker: &mut OSWorker,
    target: bex2_scheduler::RustTaskTrampolineFn,
    captures: &[Value],
) -> Value {
    worker.alloc_closure(
        bex2_rust_closure_trampoline as *const u8,
        target as *const u8,
        0,
        captures,
    )
}

/// Reads capture slot `idx` from the `ClosureObject` passed as `args[0]`.
unsafe fn closure_capture(args: *const Value, idx: usize) -> Value {
    let clo_val = unsafe { *args };
    let clo = clo_val.as_ptr_unchecked().cast::<ClosureObject>();
    unsafe { atomic_load_value_relaxed(ClosureObject::captures_ptr(clo).add(idx)) }
}

/// Allocates an orphan `StringSliceObject` pointing into a large inline `StringObject`
/// so Cheney GC's pass-2 slice flattening will flatten it into a standalone `StringObject`.
fn alloc_flattenable_slice(worker: &mut OSWorker, prefix_len: usize, needle: &str) -> Value {
    let mut full = "X".repeat(prefix_len);
    let offset = full.len();
    full.push_str(needle);
    full.push_str(&"Y".repeat(prefix_len));
    let parent_val = worker.alloc_inline_string(full.as_bytes());
    let parent_ptr = parent_val.as_ptr_unchecked().cast::<StringObject>();
    unsafe { worker.alloc_string_slice(parent_ptr, offset, needle.len()) }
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
        let msg = w.alloc_string("static-ready");
        w.set_global(0, msg);
    }

    unsafe extern "C" fn read_global_and_reinit(
        worker: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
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
    scheduler_a.set_static_pkg_count(3);

    assert!(!scheduler_a.pkg_init.is_static_init_done());
    unsafe { scheduler_a.run_program_init_once(&mut worker_a, counting_init) };
    assert!(!worker_a.has_exception());
    assert!(scheduler_a.pkg_init.is_static_init_done());
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);

    // Calling again on the same Runtime is a 0-lock no-op.
    unsafe { scheduler_a.run_program_init_once(&mut worker_a, counting_init) };
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);

    // Static pkg_id < static_pkg_count returns PKG_INIT_SKIP with zero locks.
    let mut wait_future = Value::NULL;
    for static_id in 0..3u32 {
        let status = unsafe {
            baml_rt_pkg_init_begin(
                ptr::from_mut(worker_a.as_mut()).cast::<OSWorkerHeader>(),
                static_id,
                1,
                &raw mut wait_future,
            )
        };
        assert_eq!(status, PKG_INIT_SKIP);
    }

    // Running root task with init re-verifies fast path inside BexTask.
    #[cfg(target_arch = "aarch64")]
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
        assert_eq!(res, Value::int(100));
        assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);
    }
    #[cfg(not(target_arch = "aarch64"))]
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

#[cfg(target_arch = "aarch64")]
#[test]
fn static_program_init_supports_spawn_await_sleep_and_worker_migration() {
    static CHILD_RAN: AtomicUsize = AtomicUsize::new(0);
    static INIT_RAN: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn child_task_body(
        mut worker: *mut OSWorker,
        args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let base = unsafe { closure_capture(args, 0) }.as_int().unwrap_or(0);
        // Sleep 8ms and yield to exercise timer heap + cross-OSWorker migration.
        worker = unsafe { task_sleep_ns(worker, 8_000_000, false) };
        worker = unsafe { task_yield(worker) };
        CHILD_RAN.fetch_add(1, Ordering::SeqCst);
        let msg = unsafe { (&mut *worker).alloc_string(&format!("child-{base}")) };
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
        let combined = unsafe { (&mut *worker).alloc_string("async-init-complete") };
        unsafe { (&mut *worker).set_global(2, combined) };
    }

    unsafe extern "C" fn verify_main(
        worker_raw: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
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
    assert_eq!(result, Value::int(42));
    assert_eq!(INIT_RAN.load(Ordering::SeqCst), 1);
    assert_eq!(CHILD_RAN.load(Ordering::SeqCst), 2);
    assert!(scheduler.pkg_init.is_static_init_done());

    scheduler.detach();
}

// ============================================================================
// 3. Concurrent Static `baml_program_init` Waiters & Failure Propagation
// ============================================================================

#[cfg(target_arch = "aarch64")]
#[test]
fn static_program_init_concurrent_waiters_and_failure_gc_rooting() {
    static SLOW_STATIC_CALLS: AtomicUsize = AtomicUsize::new(0);
    static FAIL_STATIC_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn slow_static_init(worker_raw: *mut c_void) {
        SLOW_STATIC_CALLS.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        worker = unsafe { task_sleep_ns(worker, 20_000_000, false) };
        let val = unsafe { (&mut *worker).alloc_string("shared-static-global") };
        unsafe { (&mut *worker).set_global(0, val) };
    }

    unsafe extern "C" fn static_racer_task(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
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
        _argc: usize,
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
        worker = unsafe { task_sleep_ns(worker, 15_000_000, false) };
        let w = unsafe { &mut *worker };
        let slice_err = alloc_flattenable_slice(w, 256, "static-boom-slice");
        let mark = w.root_mark();
        let r_err = w.push_root(slice_err);
        let ctx_val = w.alloc_string("static-boom-ctx");
        let cur_err = w.get_root(r_err);
        w.pop_roots_to(mark);
        w.set_exception_with_context(cur_err, ctx_val);
    }

    unsafe extern "C" fn failing_static_waiter(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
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
        _argc: usize,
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
            assert_eq!(res, Value::int(1));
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

    SLOW_STATIC_CALLS.store(0, Ordering::SeqCst);
    let runtime = Runtime::new(5, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 4);
    let res = unsafe {
        scheduler.run_rust_root_task(&mut worker, spawn_static_racers_root, ptr::null(), 0)
    };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(28));
    assert_eq!(SLOW_STATIC_CALLS.load(Ordering::SeqCst), 1);
    assert!(scheduler.pkg_init.is_static_init_done());
    scheduler.detach();

    // Now test static init failure with a flattenable `StringSliceObject` error + context!
    FAIL_STATIC_CALLS.store(0, Ordering::SeqCst);
    let runtime2 = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker2 = OSWorker::new(Arc::clone(&runtime2));
    let scheduler2 = Scheduler::with_worker_count(Arc::clone(&runtime2), 4);
    let res2 = unsafe {
        scheduler2.run_rust_root_task(&mut worker2, test_static_failure_root, ptr::null(), 0)
    };
    assert!(!worker2.has_exception());
    assert_eq!(res2, Value::int(99));
    assert_eq!(FAIL_STATIC_CALLS.load(Ordering::SeqCst), 1);
    assert!(
        !scheduler2.pkg_init.is_static_init_done(),
        "failed static init must NEVER set static_init_done"
    );
    scheduler2.detach();
}

// ============================================================================
// 4. Dynamic Diamond Dependency (`app -> {left, right} -> shared`) + Static Short-Circuit
// ============================================================================

#[cfg(target_arch = "aarch64")]
#[test]
fn dynamic_diamond_dependency_runs_shared_once_and_short_circuits_static_deps() {
    static ORDER: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();
    static SHARED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static LEFT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RIGHT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static APP_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STATIC_RESOLVE_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn noop_static_init(_worker: *mut c_void) {}
    unsafe extern "C" fn init_shared(worker_raw: *mut c_void) {
        SHARED_COUNT.fetch_add(1, Ordering::SeqCst);
        ORDER.get().unwrap().lock().unwrap().push("shared");
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        w.set_global(0, Value::int(10));
    }
    unsafe extern "C" fn init_left(worker_raw: *mut c_void) {
        LEFT_COUNT.fetch_add(1, Ordering::SeqCst);
        ORDER.get().unwrap().lock().unwrap().push("left");
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        assert_eq!(w.get_global(0), Value::int(10));
        w.set_global(1, Value::int(20));
    }
    unsafe extern "C" fn init_right(worker_raw: *mut c_void) {
        RIGHT_COUNT.fetch_add(1, Ordering::SeqCst);
        ORDER.get().unwrap().lock().unwrap().push("right");
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        assert_eq!(w.get_global(0), Value::int(10));
        w.set_global(2, Value::int(30));
    }
    unsafe extern "C" fn init_app(worker_raw: *mut c_void) {
        APP_COUNT.fetch_add(1, Ordering::SeqCst);
        ORDER.get().unwrap().lock().unwrap().push("app");
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        let sum = w.get_global(0).as_int().unwrap()
            + w.get_global(1).as_int().unwrap()
            + w.get_global(2).as_int().unwrap();
        w.set_global(3, Value::int(sum));
    }

    unsafe extern "C" fn diamond_root(
        mut worker: *mut OSWorker,
        args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let ids = unsafe { &*args.cast::<[u32; 4]>() };
        let [shared_id, left_id, right_id, app_id] = *ids;
        let shared_deps = [0u32]; // static pkg 0
        let left_deps = [1u32, shared_id]; // static pkg 1 + shared
        let right_deps = [shared_id];
        let app_deps = [0u32, left_id, right_id];

        let resolve = |pkg_id: u32| -> DynamicPackageDesc<'_> {
            if pkg_id < 2 {
                STATIC_RESOLVE_CALLS.fetch_add(1, Ordering::SeqCst);
                panic!("static package {pkg_id} must short-circuit without calling resolve!");
            }
            if pkg_id == shared_id {
                DynamicPackageDesc {
                    pkg_id: shared_id,
                    has_own_init: true,
                    dependencies: &shared_deps,
                    init_fn: Some(init_shared),
                }
            } else if pkg_id == left_id {
                DynamicPackageDesc {
                    pkg_id: left_id,
                    has_own_init: true,
                    dependencies: &left_deps,
                    init_fn: Some(init_left),
                }
            } else if pkg_id == right_id {
                DynamicPackageDesc {
                    pkg_id: right_id,
                    has_own_init: true,
                    dependencies: &right_deps,
                    init_fn: Some(init_right),
                }
            } else if pkg_id == app_id {
                DynamicPackageDesc {
                    pkg_id: app_id,
                    has_own_init: true,
                    dependencies: &app_deps,
                    init_fn: Some(init_app),
                }
            } else {
                panic!("unexpected pkg_id {pkg_id}");
            }
        };

        worker = unsafe { ensure_package_initialized(worker, app_id, &resolve) };
        assert!(!unsafe { (*worker).has_exception() });

        // Re-running must be a complete no-op (`PKG_INIT_SKIP`).
        worker = unsafe { ensure_package_initialized(worker, app_id, &resolve) };
        assert!(!unsafe { (*worker).has_exception() });

        unsafe { *out = (&*worker).get_global(3) };
        worker
    }

    let log = ORDER.get_or_init(|| Mutex::new(Vec::new()));
    log.lock().unwrap().clear();
    SHARED_COUNT.store(0, Ordering::SeqCst);
    LEFT_COUNT.store(0, Ordering::SeqCst);
    RIGHT_COUNT.store(0, Ordering::SeqCst);
    APP_COUNT.store(0, Ordering::SeqCst);
    STATIC_RESOLVE_CALLS.store(0, Ordering::SeqCst);

    let runtime = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 2);
    scheduler.set_static_pkg_count(2);

    // Run static init so static pkgs 0..2 are Done.
    unsafe { scheduler.run_program_init_once(&mut worker, noop_static_init) };
    assert!(scheduler.pkg_init.is_static_init_done());

    let shared_id = allocate_dynamic_package_id(&scheduler, true);
    let left_id = allocate_dynamic_package_id(&scheduler, true);
    let right_id = allocate_dynamic_package_id(&scheduler, true);
    let app_id = allocate_dynamic_package_id(&scheduler, true);
    assert_eq!([shared_id, left_id, right_id, app_id], [2, 3, 4, 5]);

    let ids = [shared_id, left_id, right_id, app_id];
    let res = unsafe {
        scheduler.run_rust_root_task(
            &mut worker,
            diamond_root,
            (&raw const ids).cast::<Value>(),
            0,
        )
    };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(60));
    assert_eq!(SHARED_COUNT.load(Ordering::SeqCst), 1);
    assert_eq!(LEFT_COUNT.load(Ordering::SeqCst), 1);
    assert_eq!(RIGHT_COUNT.load(Ordering::SeqCst), 1);
    assert_eq!(APP_COUNT.load(Ordering::SeqCst), 1);
    assert_eq!(STATIC_RESOLVE_CALLS.load(Ordering::SeqCst), 0);

    let recorded = ORDER.get().unwrap().lock().unwrap().clone();
    assert_eq!(recorded, vec!["shared", "left", "right", "app"]);

    scheduler.detach();
}

// ============================================================================
// 5. Concurrent `BexTask`s Racing on Suspended Dynamic Package Init (`PKG_INIT_WAIT`)
// ============================================================================

#[cfg(target_arch = "aarch64")]
#[test]
fn concurrent_tasks_race_on_suspended_dynamic_pkg_init_without_blocking_worker() {
    static DYN_INIT_CALLS: AtomicUsize = AtomicUsize::new(0);
    static WAITERS_SEEN: AtomicUsize = AtomicUsize::new(0);
    static TARGET_PKG_ID: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn slow_dynamic_init(worker_raw: *mut c_void) {
        DYN_INIT_CALLS.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        // Suspend on timer + yield so concurrent racing BexTasks hit `PKG_INIT_WAIT`
        // AND prove waiting does not block OSWorkers (even on a 1-worker scheduler!).
        worker = unsafe { task_sleep_ns(worker, 20_000_000, false) };
        worker = unsafe { task_yield(worker) };
        let val = unsafe { (&mut *worker).alloc_string("dynamic-initialized-value") };
        unsafe { (&mut *worker).set_global(0, val) };
    }

    unsafe extern "C" fn racing_worker_task(
        mut worker: *mut OSWorker,
        args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let pkg_id = u32::try_from(unsafe { closure_capture(args, 0) }.as_int().unwrap()).unwrap();
        let task = unsafe { (*worker).header.current_task.cast::<BexTask>() };
        let mut wait_future = Value::NULL;
        let status = unsafe {
            baml_rt_pkg_init_begin(
                worker.cast::<OSWorkerHeader>(),
                pkg_id,
                1,
                &raw mut wait_future,
            )
        };
        match status {
            PKG_INIT_RUN => {
                worker =
                    unsafe { bex2_scheduler::call_program_init_in_task(worker, slow_dynamic_init) };
                unsafe { baml_rt_pkg_init_end(worker.cast::<OSWorkerHeader>(), pkg_id) };
            }
            PKG_INIT_WAIT => {
                WAITERS_SEEN.fetch_add(1, Ordering::SeqCst);
                let (w_next, _res) = unsafe { task_await_future(worker, wait_future, false) };
                worker = unsafe { (*task).current_worker.cast::<OSWorker>() };
                let _ = w_next;
            }
            PKG_INIT_SKIP => {}
            other => panic!("unexpected status {other}"),
        }
        assert!(!unsafe { (*worker).has_exception() });
        let g = unsafe { (&*worker).get_global(0) };
        assert_eq!(
            read_baml_string(g).as_deref(),
            Some("dynamic-initialized-value")
        );
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn race_root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let pkg_id = TARGET_PKG_ID.load(Ordering::Acquire);

        // Spawn 6 racing BexTasks on a SINGLE-OSWorker scheduler AND a multi-worker one!
        for i in 0..6usize {
            let clo = make_rust_task_closure(
                unsafe { &mut *worker },
                racing_worker_task,
                &[Value::int(i64::from(pkg_id))],
            );
            let (w_next, future) = unsafe { task_spawn_simple(worker, clo) };
            worker = w_next;
            unsafe { (&mut *worker).set_global(1 + i, future) };
        }

        let mut completed = 0i64;
        for i in 0..6usize {
            let future = unsafe { (&*worker).get_global(1 + i) };
            let (w_next, res) = unsafe { task_await_future(worker, future, false) };
            worker = w_next;
            assert!(!unsafe { (*worker).has_exception() });
            completed += res.as_int().unwrap_or(0);
        }
        unsafe { *out = Value::int(completed) };
        worker
    }

    // Run on BOTH 1 OSWorker (proves waiters NEVER block their OSWorker!) and 4 OSWorkers!
    for num_workers in [1usize, 4usize] {
        DYN_INIT_CALLS.store(0, Ordering::SeqCst);
        WAITERS_SEEN.store(0, Ordering::SeqCst);

        let runtime = Runtime::new(8, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&runtime));
        let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), num_workers);
        let pkg_id = allocate_dynamic_package_id(&scheduler, true);
        TARGET_PKG_ID.store(pkg_id, Ordering::Release);

        let res = unsafe { scheduler.run_rust_root_task(&mut worker, race_root, ptr::null(), 0) };
        assert!(!worker.has_exception());
        assert_eq!(res, Value::int(6));
        assert_eq!(
            DYN_INIT_CALLS.load(Ordering::SeqCst),
            1,
            "dynamic init must run exactly once (workers={num_workers})"
        );
        assert!(
            WAITERS_SEEN.load(Ordering::SeqCst) >= 1,
            "at least one racing BexTask must observe PKG_INIT_WAIT (workers={num_workers})"
        );
        scheduler.detach();
    }
}

// ============================================================================
// 6. Cross-OSWorker Migration Cycle Detection (`owner_task: *mut BexTask`)
// ============================================================================

#[cfg(target_arch = "aarch64")]
#[test]
fn cross_worker_migration_cycle_detection_tracks_bex_task_not_worker_id() {
    static CYCLE_PKG_X: AtomicU32 = AtomicU32::new(0);
    static MIGRATED_WORKERS: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn busy_spinner(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for _ in 0..8 {
            worker = unsafe { task_yield(worker) };
        }
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn cycle_after_migration_task(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let pkg_x = CYCLE_PKG_X.load(Ordering::Acquire);
        let start_worker_id = unsafe { (*worker).header.worker_id };
        let start_task = unsafe { (*worker).header.current_task };

        // 1. Claim `pkg_x` (`has_own_init = true`).
        let mut wait_future = Value::NULL;
        let st1 = unsafe {
            baml_rt_pkg_init_begin(
                worker.cast::<OSWorkerHeader>(),
                pkg_x,
                1,
                &raw mut wait_future,
            )
        };
        assert_eq!(st1, PKG_INIT_RUN);

        // 2. Spawn peer tasks and yield/sleep so this BexTask migrates across OSWorkers.
        for i in 0..4usize {
            let clo = make_rust_task_closure(unsafe { &mut *worker }, busy_spinner, &[]);
            let (w_next, future) = unsafe { task_spawn_simple(worker, clo) };
            worker = w_next;
            unsafe { (&mut *worker).set_global(i, future) };
        }
        for _ in 0..16 {
            worker = unsafe { task_sleep_ns(worker, 1_000_000, false) };
            worker = unsafe { task_yield(worker) };
            if unsafe { (*worker).header.worker_id } != start_worker_id {
                MIGRATED_WORKERS.store(true, Ordering::Release);
            }
        }
        assert_eq!(
            unsafe { (*worker).header.current_task },
            start_task,
            "BexTask identity must remain invariant across OSWorker migrations"
        );

        // 3. Re-enter `pkg_x` on the SAME BexTask (potentially on a DIFFERENT OSWorker!):
        // MUST be caught as InitCycle (`PKG_INIT_ERROR`)!
        let st2 = unsafe {
            baml_rt_pkg_init_begin(
                worker.cast::<OSWorkerHeader>(),
                pkg_x,
                1,
                &raw mut wait_future,
            )
        };
        assert_eq!(
            st2, PKG_INIT_ERROR,
            "re-entry after migration must detect InitCycle"
        );
        assert!(unsafe { (*worker).has_exception() });

        // End `pkg_x` so it transitions `Initializing -> Failed` with the cycle error!
        unsafe { baml_rt_pkg_init_end(worker.cast::<OSWorkerHeader>(), pkg_x) };

        let (err_val, _ctx) = unsafe { (&mut *worker).take_exception() }
            .expect("cycle error must be stored on worker");
        let err_str = read_baml_string(err_val).unwrap_or_default();
        assert!(
            err_str.contains("cyclic package initialization"),
            "unexpected cycle error: {err_str}"
        );

        // Await spawned spinners so background tasks finish cleanly.
        for i in 0..4usize {
            let future = unsafe { (&*worker).get_global(i) };
            let (w_next, _) = unsafe { task_await_future(worker, future, false) };
            worker = w_next;
        }

        // Subsequent call to `pkg_x` MUST observe cached `Failed` (`PKG_INIT_ERROR`).
        let st3 = unsafe {
            baml_rt_pkg_init_begin(
                worker.cast::<OSWorkerHeader>(),
                pkg_x,
                1,
                &raw mut wait_future,
            )
        };
        assert_eq!(st3, PKG_INIT_ERROR);
        let _ = unsafe { (&mut *worker).take_exception() };

        unsafe { *out = Value::int(55) };
        worker
    }

    unsafe extern "C" fn root_wrapper(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let clo = make_rust_task_closure(unsafe { &mut *worker }, cycle_after_migration_task, &[]);
        let (w1, future) = unsafe { task_spawn_simple(worker, clo) };
        let (w2, res) = unsafe { task_await_future(w1, future, false) };
        assert!(!unsafe { (*w2).has_exception() });
        unsafe { *out = res };
        w2
    }

    MIGRATED_WORKERS.store(false, Ordering::SeqCst);
    let runtime = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 4);
    let pkg_x = allocate_dynamic_package_id(&scheduler, true);
    CYCLE_PKG_X.store(pkg_x, Ordering::Release);

    let res = unsafe { scheduler.run_rust_root_task(&mut worker, root_wrapper, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(55));
    scheduler.detach();
}

// ============================================================================
// 7. Prelude Passthrough Cycle (`pkg_0 <-> pkg_1`, `has_own_init = false`)
// ============================================================================

#[cfg(target_arch = "aarch64")]
#[test]
fn prelude_passthrough_cycle_terminates_cleanly_with_skip() {
    static LEAF_INIT_RUNS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn leaf_init(worker_raw: *mut c_void) {
        LEAF_INIT_RUNS.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        worker = unsafe { task_yield(worker) };
        let s = unsafe { (&mut *worker).alloc_string("leaf-ok") };
        unsafe { (&mut *worker).set_global(0, s) };
    }

    unsafe extern "C" fn prelude_cycle_root(
        mut worker: *mut OSWorker,
        args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let ids = unsafe { &*args.cast::<[u32; 3]>() };
        let [pkg_0, pkg_1, leaf] = *ids;
        let deps_0 = [pkg_1, leaf];
        let deps_1 = [pkg_0];
        let deps_leaf: [u32; 0] = [];

        let resolve = |pkg_id: u32| -> DynamicPackageDesc<'_> {
            if pkg_id == pkg_0 {
                DynamicPackageDesc {
                    pkg_id: pkg_0,
                    has_own_init: false,
                    dependencies: &deps_0,
                    init_fn: None,
                }
            } else if pkg_id == pkg_1 {
                DynamicPackageDesc {
                    pkg_id: pkg_1,
                    has_own_init: false,
                    dependencies: &deps_1,
                    init_fn: None,
                }
            } else if pkg_id == leaf {
                DynamicPackageDesc {
                    pkg_id: leaf,
                    has_own_init: true,
                    dependencies: &deps_leaf,
                    init_fn: Some(leaf_init),
                }
            } else {
                panic!("unexpected pkg_id {pkg_id}");
            }
        };

        worker = unsafe { ensure_package_initialized(worker, pkg_0, &resolve) };
        assert!(
            !unsafe { (*worker).has_exception() },
            "prelude cycle with has_own_init=false must NOT error"
        );
        assert_eq!(
            read_baml_string(unsafe { (&*worker).get_global(0) }).as_deref(),
            Some("leaf-ok")
        );

        // Both prelude packages are now `Done`: subsequent begin returns `PKG_INIT_SKIP`.
        let mut wait_future = Value::NULL;
        for pid in [pkg_0, pkg_1, leaf] {
            let st = unsafe {
                baml_rt_pkg_init_begin(
                    worker.cast::<OSWorkerHeader>(),
                    pid,
                    0,
                    &raw mut wait_future,
                )
            };
            assert_eq!(st, PKG_INIT_SKIP);
        }

        unsafe { *out = Value::int(88) };
        worker
    }

    LEAF_INIT_RUNS.store(0, Ordering::SeqCst);
    let runtime = Runtime::new(1, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 2);
    let pkg_0 = allocate_dynamic_package_id(&scheduler, false);
    let pkg_1 = allocate_dynamic_package_id(&scheduler, false);
    let leaf = allocate_dynamic_package_id(&scheduler, true);

    let ids = [pkg_0, pkg_1, leaf];
    let res = unsafe {
        scheduler.run_rust_root_task(
            &mut worker,
            prelude_cycle_root,
            (&raw const ids).cast::<Value>(),
            0,
        )
    };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(88));
    assert_eq!(LEAF_INIT_RUNS.load(Ordering::SeqCst), 1);

    scheduler.detach();
}

// ============================================================================
// 8. Dynamic Failure Propagation, Waiter Awakening, and GC Rooting (+ Slice Flattening)
// ============================================================================

#[cfg(target_arch = "aarch64")]
#[test]
fn dynamic_failure_propagates_to_waiters_and_survives_gc_and_slice_flattening() {
    static FAIL_DEP_CALLS: AtomicUsize = AtomicUsize::new(0);
    static FAIL_DEP_ID: AtomicU32 = AtomicU32::new(0);
    static APP_DEP_ID: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn failing_dep_init(worker_raw: *mut c_void) {
        FAIL_DEP_CALLS.fetch_add(1, Ordering::SeqCst);
        let mut worker = worker_raw.cast::<OSWorker>();
        // Sleep so concurrent waiters park on `PKG_INIT_WAIT`, and trigger GC mid-init
        // so `Initializing.future` is tested under STW Cheney GC!
        worker = unsafe { task_sleep_ns(worker, 15_000_000, false) };
        unsafe { (&mut *worker).collect(0) };

        let w = unsafe { &mut *worker };
        let err_slice = alloc_flattenable_slice(w, 256, "dyn-dep-failed-slice");
        let mark = w.root_mark();
        let r_err = w.push_root(err_slice);
        let ctx_str = w.alloc_string("dyn-dep-context-info");
        let cur_err = w.get_root(r_err);
        w.pop_roots_to(mark);
        w.set_exception_with_context(cur_err, ctx_str);
    }

    unsafe extern "C" fn waiter_task(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let dep_id = FAIL_DEP_ID.load(Ordering::Acquire);
        let app_id = APP_DEP_ID.load(Ordering::Acquire);
        let app_deps = [dep_id];
        let dep_deps: [u32; 0] = [];

        let resolve = |pkg_id: u32| -> DynamicPackageDesc<'_> {
            if pkg_id == dep_id {
                DynamicPackageDesc {
                    pkg_id: dep_id,
                    has_own_init: true,
                    dependencies: &dep_deps,
                    init_fn: Some(failing_dep_init),
                }
            } else {
                DynamicPackageDesc {
                    pkg_id: app_id,
                    has_own_init: true,
                    dependencies: &app_deps,
                    init_fn: None,
                }
            }
        };

        worker = unsafe { ensure_package_initialized(worker, app_id, &resolve) };
        let (err_val, ctx_val) = unsafe { (&mut *worker).take_exception() }
            .expect("every racing caller must observe dynamic dep failure");
        assert_eq!(
            read_baml_string(err_val).as_deref(),
            Some("dyn-dep-failed-slice")
        );
        assert_eq!(
            read_baml_string(ctx_val).as_deref(),
            Some("dyn-dep-context-info")
        );
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn failure_root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for i in 0..4usize {
            let clo = make_rust_task_closure(unsafe { &mut *worker }, waiter_task, &[]);
            let (w_next, future) = unsafe { task_spawn_simple(worker, clo) };
            worker = w_next;
            unsafe { (&mut *worker).set_global(i, future) };
        }
        let mut ok_count = 0i64;
        for i in 0..4usize {
            let future = unsafe { (&*worker).get_global(i) };
            let (w_next, res) = unsafe { task_await_future(worker, future, false) };
            worker = w_next;
            assert!(!unsafe { (*worker).has_exception() });
            ok_count += res.as_int().unwrap_or(0);
        }

        // Force several Cheney semi-space flips AFTER failure to prove `Failed { error, context }`
        // stays GC-rooted and flattens the orphan `StringSliceObject` cleanly!
        for _ in 0..4 {
            let _garbage = unsafe { (&mut *worker).alloc_string("gc-churn-payload-0123456789") };
            unsafe { (&mut *worker).collect(0) };
        }

        // Subsequent caller on `dep_id` immediately observes `PKG_INIT_ERROR` with the
        // GC-relocated + flattened error and context values!
        let dep_id = FAIL_DEP_ID.load(Ordering::Acquire);
        let mut wait_future = Value::NULL;
        let st = unsafe {
            baml_rt_pkg_init_begin(
                worker.cast::<OSWorkerHeader>(),
                dep_id,
                1,
                &raw mut wait_future,
            )
        };
        assert_eq!(st, PKG_INIT_ERROR);
        let (err_val, ctx_val) = unsafe { (&mut *worker).take_exception() }
            .expect("subsequent caller must observe cached Failed exception");
        assert_eq!(
            err_val.type_id(),
            tag::STRING,
            "orphan StringSliceObject stored in Failed must be flattened to STRING by GC"
        );
        assert_eq!(
            read_baml_string(err_val).as_deref(),
            Some("dyn-dep-failed-slice")
        );
        assert_eq!(
            read_baml_string(ctx_val).as_deref(),
            Some("dyn-dep-context-info")
        );

        unsafe { *out = Value::int(ok_count) };
        worker
    }

    FAIL_DEP_CALLS.store(0, Ordering::SeqCst);
    let runtime = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 4);
    let dep_id = allocate_dynamic_package_id(&scheduler, true);
    let app_id = allocate_dynamic_package_id(&scheduler, true);
    FAIL_DEP_ID.store(dep_id, Ordering::Release);
    APP_DEP_ID.store(app_id, Ordering::Release);

    let res = unsafe { scheduler.run_rust_root_task(&mut worker, failure_root, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(4));
    assert_eq!(FAIL_DEP_CALLS.load(Ordering::SeqCst), 1);

    scheduler.detach();
}
