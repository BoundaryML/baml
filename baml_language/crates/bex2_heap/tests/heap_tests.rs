//! Multi-worker heap, `AllocationBuffer`, Stop-The-World safepoint, space sizing,
//! and non-moving `BytesObject`/`ExternalStringObject` GC sweep tests for `bex2_heap`.

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use bex2_heap::{
    EXTERNAL_STRING_THRESHOLD, GcStats, LINEAR_GROWTH_THRESHOLD, ONE_MIB, OSWorker, Runtime,
    StackMaps, next_space_size_for,
};
use bex2_heap_types::{
    object::{
        BytesObject, ClassObject, ExternalStringObject, InstanceObject, OwnedObject, StringObject,
    },
    value::{ObjectHeader, Value, tag},
};

#[test]
fn space_sizing_geometric_below_32mib_and_1mib_above() {
    assert_eq!(next_space_size_for(500), 512);
    assert_eq!(next_space_size_for(4096), 4096);
    assert_eq!(next_space_size_for(4097), 8192);
    assert_eq!(
        next_space_size_for(LINEAR_GROWTH_THRESHOLD),
        LINEAR_GROWTH_THRESHOLD
    );
    assert_eq!(
        next_space_size_for(LINEAR_GROWTH_THRESHOLD + 1),
        LINEAR_GROWTH_THRESHOLD + ONE_MIB
    );
    assert_eq!(
        next_space_size_for(LINEAR_GROWTH_THRESHOLD + ONE_MIB + 123),
        LINEAR_GROWTH_THRESHOLD + 2 * ONE_MIB
    );
}

#[test]
fn non_moving_bytes_and_external_string_arc_sweep_and_drop() {
    let mut worker = OSWorker::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 8 * 1024);

    // 1. BytesObject wrapping an explicit Arc<[u8]>: non-moving data_ptr + refcount drop on sweep.
    let bytes_arc: Arc<[u8]> = Arc::from(vec![0xABu8; 8192]);
    let bytes_data_ptr = bytes_arc.as_ptr();
    let bytes_weak = Arc::downgrade(&bytes_arc);
    let bytes_val = worker.alloc_bytes_from_arc(bytes_arc);
    assert_eq!(bytes_val.type_id(), tag::BYTES);
    assert_eq!(bytes_weak.strong_count(), 1);
    worker.set_global(0, bytes_val);

    // 2. ExternalStringObject >= 4 KiB via alloc_string AND via alloc_external_string_from_arc.
    let large_text = "x".repeat(EXTERNAL_STRING_THRESHOLD + 512);
    let auto_ext = worker.alloc_string(&large_text);
    assert_eq!(
        auto_ext.type_id(),
        tag::EXTERNAL_STRING,
        "strings >= 4 KiB must use ExternalStringObject"
    );
    let r_auto_ext = worker.push_root(auto_ext);

    let ext_arc: Arc<[u8]> = Arc::from("hello-external-".repeat(400).into_bytes());
    let ext_data_ptr = ext_arc.as_ptr();
    let ext_weak = Arc::downgrade(&ext_arc);
    let ext_val = worker.alloc_external_string_from_arc(ext_arc);
    assert_eq!(ext_val.type_id(), tag::EXTERNAL_STRING);
    assert_eq!(ext_weak.strong_count(), 1);
    worker.set_global(1, ext_val);

    // 3. Allocate unreachable BytesObject and ExternalStringObject to verify sweep drops them.
    let dead_bytes_arc: Arc<[u8]> = Arc::from(vec![0xCDu8; 4096]);
    let dead_bytes_weak = Arc::downgrade(&dead_bytes_arc);
    let _dead_bytes = worker.alloc_bytes_from_arc(dead_bytes_arc);

    let dead_str_arc: Arc<[u8]> = Arc::from("z".repeat(6000).into_bytes());
    let dead_str_weak = Arc::downgrade(&dead_str_arc);
    let _dead_str = worker.alloc_external_string_from_arc(dead_str_arc);

    // Force multiple Stop-The-World GCs.
    worker.collect(0);
    worker.collect(0);

    // Dead external buffers were swept and their Arc refcounts dropped to 0!
    assert!(
        dead_bytes_weak.upgrade().is_none(),
        "unreachable BytesObject Arc<[u8]> must be dropped on GC sweep"
    );
    assert!(
        dead_str_weak.upgrade().is_none(),
        "unreachable ExternalStringObject Arc<[u8]> must be dropped on GC sweep"
    );

    // Live buffers survived, kept strong_count == 1, and NEVER moved their off-heap data_ptr!
    assert_eq!(bytes_weak.strong_count(), 1);
    assert_eq!(ext_weak.strong_count(), 1);
    let relocated_bytes = worker
        .get_global(0)
        .as_ptr_unchecked()
        .cast::<BytesObject>();
    let relocated_ext = worker
        .get_global(1)
        .as_ptr_unchecked()
        .cast::<ExternalStringObject>();
    unsafe {
        assert_eq!((*relocated_bytes).len, 8192);
        assert_eq!((*relocated_bytes).data_ptr.cast_const(), bytes_data_ptr);
        assert_eq!((*relocated_ext).data_ptr, ext_data_ptr);
        let auto_ptr = worker
            .get_root(r_auto_ext)
            .as_ptr_unchecked()
            .cast::<ExternalStringObject>();
        assert_eq!((*auto_ptr).byte_len, large_text.len());
    }

    // Now clear the roots and collect: live Arcs must drop to 0!
    worker.set_global(0, Value::NULL);
    worker.set_global(1, Value::NULL);
    worker.pop_roots_to(0);
    worker.collect(0);

    assert!(bytes_weak.upgrade().is_none());
    assert!(ext_weak.upgrade().is_none());
}

static HOOK_CALLS: AtomicUsize = AtomicUsize::new(0);
static HOOK_LAST_LIVE: AtomicUsize = AtomicUsize::new(0);

fn record_gc_complete(start_ticks: u64, end_ticks: u64, stats: GcStats) {
    assert!(end_ticks >= start_ticks);
    assert!(stats.collections > 0);
    assert!(stats.heap_size > 0);
    HOOK_LAST_LIVE.store(stats.live_bytes, Ordering::SeqCst);
    HOOK_CALLS.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn eight_thread_concurrent_allocation_buffer_and_stw_gc_stress() {
    const THREADS: usize = 8;
    let runtime =
        Runtime::with_initial_heap_size(THREADS, StackMaps::empty(), ptr::null(), 128 * 1024);
    let stress = runtime.heap.is_stress_gc();
    let iters = if stress { 25 } else { 1_500 };

    let before_hooks = HOOK_CALLS.load(Ordering::SeqCst);
    runtime
        .safepoint
        .set_on_gc_complete(Some(record_gc_complete));

    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::with_capacity(THREADS);

    for tid in 0..THREADS {
        let rt = Arc::clone(&runtime);
        let bar = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut worker = OSWorker::new(rt);
            bar.wait();

            let mut rooted = Vec::with_capacity(32);
            for i in 0..iters {
                let text = format!("worker-{tid}-iter-{i:05}");
                let val = worker.alloc_string(&text);
                if i % 73 == 0 {
                    worker.set_global(tid, val);
                }
                if i % 17 == 0 {
                    // Retain rolling window of rooted strings across GCs.
                    if rooted.len() == 16 {
                        worker.pop_roots_to(0);
                        rooted.clear();
                    }
                    let slot = worker.push_root(val);
                    rooted.push((slot, text));
                }
                if i % 50 == 0 {
                    // Also allocate an oversized 20 KiB array storage (carved directly from heap.bump).
                    let _oversized = worker.alloc_array_storage(1300);
                }
                // Periodically validate all rooted strings survived relocation intact.
                if i % 10 == 0 {
                    for &(slot, ref expected) in &rooted {
                        let v = worker.get_root(slot);
                        assert_eq!(v.type_id(), tag::STRING);
                        let s_obj = v.as_ptr_unchecked().cast::<StringObject>();
                        let got = unsafe {
                            std::str::from_utf8(std::slice::from_raw_parts(
                                StringObject::data_ptr(s_obj),
                                (*s_obj).byte_len,
                            ))
                            .unwrap()
                        };
                        assert_eq!(got, expected.as_str());
                    }
                }
            }
            // Also exercise IN_NATIVE and IDLE transitions while peers continue allocating/GCing!
            worker.enter_native();
            thread::sleep(Duration::from_millis(2));
            worker.exit_native();
            worker.enter_idle();
            thread::sleep(Duration::from_millis(2));
            worker.exit_idle();
        }));
    }

    for h in handles {
        h.join().expect("worker thread must not panic");
    }

    assert!(
        runtime.heap.collections() >= 1,
        "expected concurrent allocations to trigger Stop-The-World GCs"
    );
    assert!(
        HOOK_CALLS.load(Ordering::SeqCst) > before_hooks,
        "expected on_gc_complete hook to fire after STW resumes"
    );
}

#[test]
fn stw_safepoint_responsiveness_against_tight_call_free_loop() {
    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 64 * 1024);
    let done = Arc::new(AtomicBool::new(false));
    let started = Arc::new(Barrier::new(2));
    let loop_polls = Arc::new(AtomicUsize::new(0));
    let loop_iters = Arc::new(AtomicUsize::new(0));

    let rt_spinner = Arc::clone(&runtime);
    let done_spinner = Arc::clone(&done);
    let started_spinner = Arc::clone(&started);
    let polls_spinner = Arc::clone(&loop_polls);
    let iters_spinner = Arc::clone(&loop_iters);

    // Worker 1: simulates compiled call-free loop polling the sign bit of `worker.header.stack_limit`!
    let spinner = thread::spawn(move || {
        let mut worker = OSWorker::new(rt_spinner);
        let pinned = worker.alloc_string("spinner-live-root");
        let r_pinned = worker.push_root(pinned);
        worker.enter_native();
        started_spinner.wait();
        worker.exit_native();

        while !done_spinner.load(Ordering::Relaxed) {
            iters_spinner.fetch_add(1, Ordering::Relaxed);
            // Exact 2-instruction compiled backedge check: `(stack_limit as isize) < 0`.
            #[allow(clippy::cast_possible_wrap)]
            let limit_signed = worker.stack_limit_atomic().load(Ordering::Relaxed) as isize;
            if limit_signed < 0 {
                polls_spinner.fetch_add(1, Ordering::Relaxed);
                worker.poll_safepoint();
            }
        }

        // Verify rooted string survived all 50 STW GCs cleanly!
        let v = worker.get_root(r_pinned);
        assert_eq!(v.type_id(), tag::STRING);
        let obj = v.as_ptr_unchecked().cast::<StringObject>();
        let got = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(
                StringObject::data_ptr(obj),
                (*obj).byte_len,
            ))
            .unwrap()
        };
        assert_eq!(got, "spinner-live-root");
    });

    // Worker 2: triggers 50 Stop-The-World GCs while Worker 1 spins in its tight loop!
    let mut gc_worker = OSWorker::new(Arc::clone(&runtime));
    gc_worker.enter_native();
    started.wait();
    gc_worker.exit_native();

    let start_time = Instant::now();
    for _ in 0..50 {
        // Wait until spinner has actively resumed its tight call-free loop before next STW.
        let prev_iters = loop_iters.load(Ordering::Relaxed);
        while loop_iters.load(Ordering::Relaxed) == prev_iters {
            std::hint::spin_loop();
        }
        gc_worker.collect(0);
    }
    let elapsed = start_time.elapsed();
    done.store(true, Ordering::Relaxed);
    gc_worker.enter_native();
    spinner.join().expect("spinner thread must not panic");
    gc_worker.exit_native();

    assert!(
        runtime.heap.collections() >= 50,
        "expected >= 50 STW collections"
    );
    assert!(
        loop_polls.load(Ordering::Relaxed) >= 50,
        "expected spinner backedge poll to trap on every STW poison"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "50 STW safepoints against tight loop took too long: {elapsed:?}"
    );
}

#[test]
fn cleanup_instances_revived_before_native_sweep_and_rooted_across_nested_gc() {
    static OWNED_DROPPED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static CLEANUP_RUNS: AtomicUsize = AtomicUsize::new(0);
    static CLEANUP_SAW_VALID_FIELDS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn owned_drop(data: *mut c_void) {
        let flag = unsafe { &*data.cast::<AtomicBool>() };
        flag.store(true, Ordering::SeqCst);
        OWNED_DROPPED_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn instance_cleanup(worker: *mut c_void, inst_raw: *mut u8) {
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let inst = inst_raw.cast::<InstanceObject>();
        // Instance itself must have a valid non-forwarded header in to-space.
        assert!(!unsafe { (*inst).header }.is_forwarded());
        assert_eq!(unsafe { (*inst).header }.type_id(), tag::INSTANCE);

        let slots = unsafe { InstanceObject::slots_ptr(inst) };
        let str_val = unsafe { *slots.add(0) };
        let owned_val = unsafe { *slots.add(1) };
        let bytes_val = unsafe { *slots.add(2) };

        // Slot 0: shared live string must NOT be a forwarded header.
        assert_eq!(str_val.type_id(), tag::STRING);
        let s_obj = str_val.as_ptr_unchecked().cast::<StringObject>();
        assert!(!unsafe { (*s_obj).header }.is_forwarded());
        let s = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(
                StringObject::data_ptr(s_obj),
                (*s_obj).byte_len,
            ))
            .unwrap()
        };
        assert_eq!(s, "shared-live-string");

        // Slot 1: THIS instance's OwnedObject must NOT have been dropped before cleanup ran!
        assert_eq!(owned_val.type_id(), tag::OWNED);
        let owned_obj = owned_val.as_ptr_unchecked().cast::<OwnedObject>();
        assert!(!unsafe { (*owned_obj).header }.is_forwarded());
        let dropped_flag = unsafe { &*(*owned_obj).data.cast::<AtomicBool>() };
        assert!(
            !dropped_flag.load(Ordering::SeqCst),
            "OwnedObject referenced by cleanup instance must not be dropped before cleanup_fn"
        );

        // Slot 2: BytesObject backing must still be readable!
        assert_eq!(bytes_val.type_id(), tag::BYTES);
        let b_obj = bytes_val.as_ptr_unchecked().cast::<BytesObject>();
        let slice = unsafe { std::slice::from_raw_parts((*b_obj).data_ptr, (*b_obj).len) };
        assert_eq!(slice, b"cleanup-bytes-payload");

        CLEANUP_SAW_VALID_FIELDS.fetch_add(1, Ordering::SeqCst);
        let run_idx = CLEANUP_RUNS.fetch_add(1, Ordering::SeqCst);
        // Trigger a nested GC inside the first cleanup hook to verify the second
        // queued cleanup instance stays rooted and gets relocated cleanly!
        if run_idx == 0 {
            w.collect(0);
        }
    }

    static CLASS_NAME: &[u8] = b"CleanupResource";
    static CLEANUP_CLASS: ClassObject = ClassObject {
        header: ObjectHeader::new(tag::CLASS),
        name_ptr: CLASS_NAME.as_ptr(),
        name_len: CLASS_NAME.len(),
        package_ptr: ptr::null(),
        package_len: 0,
        field_count: 3,
        generic_count: 0,
        is_enum: 0,
        has_cleanup: 1,
        is_panic: 0,
        json_omit_nulls: 0,
        _pad: 0,
        fields_ptr: ptr::null(),
        cleanup_fn: Some(instance_cleanup),
        from_json_fn: None,
        to_json_fn: None,
        eq_fn: None,
        to_string_fn: None,
        variant_count: 0,
        variants_ptr: ptr::null(),
    };

    OWNED_DROPPED_COUNT.store(0, Ordering::SeqCst);
    CLEANUP_RUNS.store(0, Ordering::SeqCst);
    CLEANUP_SAW_VALID_FIELDS.store(0, Ordering::SeqCst);

    let flags = [AtomicBool::new(false), AtomicBool::new(false)];
    let mut worker =
        OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 16 * 1024);

    // Keep a live string rooted so its old from-space copy gets forwarded during GC.
    let shared_str = worker.alloc_string("shared-live-string");
    let r_shared = worker.push_root(shared_str);

    // Allocate TWO cleanup instances and keep BOTH rooted until construction completes
    // so both become unreachable together in the same GC cycle (even under BAML_GC_STRESS=1).
    let mark_before_pair = worker.root_mark();
    for flag in &flags {
        let inst = unsafe { worker.alloc_instance(&raw const CLEANUP_CLASS) };
        let r_inst = worker.push_root(inst);
        let owned = worker.alloc_owned(
            (&raw const *flag).cast_mut().cast::<c_void>(),
            Some(owned_drop),
        );
        let r_owned = worker.push_root(owned);
        let bytes = worker.alloc_bytes(b"cleanup-bytes-payload");
        let cur_inst = worker
            .get_root(r_inst)
            .as_ptr_unchecked()
            .cast::<InstanceObject>();
        let cur_str = worker.get_root(r_shared);
        let cur_owned = worker.get_root(r_owned);
        unsafe {
            let slots = InstanceObject::slots_ptr(cur_inst);
            *slots.add(0) = cur_str;
            *slots.add(1) = cur_owned;
            *slots.add(2) = bytes;
        }
        worker.pop_roots_to(r_owned);
    }

    // Drop roots to both instances simultaneously, then run GC!
    worker.pop_roots_to(mark_before_pair);
    worker.collect(0);
    assert_eq!(CLEANUP_RUNS.load(Ordering::SeqCst), 2);
    assert_eq!(CLEANUP_SAW_VALID_FIELDS.load(Ordering::SeqCst), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 0);

    // Next GC reclaims the finalized instances and drops their OwnedObjects,
    // without ever re-running cleanup_fn!
    worker.collect(0);
    assert_eq!(CLEANUP_RUNS.load(Ordering::SeqCst), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 2);
    assert!(flags[0].load(Ordering::SeqCst));
    assert!(flags[1].load(Ordering::SeqCst));

    worker.pop_roots_to(0);
}
