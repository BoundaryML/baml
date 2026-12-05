//! Multi-worker heap, `AllocationBuffer`, Stop-The-World safepoint, space sizing,
//! `TombstoneObject` forwarding, and unified droppable-object GC sweep tests for `bex2_heap`.

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use baml_heap2_types::{
    ArenaMap, ArrayObject, ArrayStorageObject, BigIntObject, BytesObject, CalleeLayout,
    ClassAttributes, ClassHooks, ClassKind, ClassObject, ClosureObject, EntryPoint, FutureObject,
    InstanceObject, MapEntriesObject, MapObject, ObjectHeader, ObjectLayout, RustInstanceObject,
    RustPayloadKind, SharedStr, SmolStringObject, StringObject, StringSliceObject, ThinArc,
    ThinPtr, TombstoneObject, TupleObject, TypeTag, Value, tag,
};
use bex2_heap::{
    GcStats, LINEAR_GROWTH_THRESHOLD, ONE_MIB, OSWorker, Runtime, StackMaps, next_space_size_for,
    read_string_str,
};

/// Test-only owned heap-allocated `ClassObject` with `field_count` logical slots
/// (empty trailing `ClassField`s — safe as long as `field_count` is only used for
/// `InstanceObject` slot count and we never drop uninitialized `ClassField`s).
struct TestClassBox {
    ptr: NonNull<u8>,
    layout: Layout,
}

impl TestClassBox {
    fn new(name: &str, field_count: u16, kind: ClassKind, hooks: ClassHooks) -> Self {
        // Allocate enough space for prefix (no trailing ClassField initialization needed since
        // we only drop the prefix fields explicitly or leak in test teardown — here we use
        // field_count = 0 in prefix? No, `alloc_instance` reads `field_count`, so allocate
        // `ClassObject::alloc_size(field_count)` zeroed and drop `name` manually).
        let size = ClassObject::alloc_size(usize::from(field_count));
        let layout = Layout::from_size_align(size, 16).unwrap();
        let ptr = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
        unsafe {
            ClassObject::init_prefix(
                ptr.as_ptr(),
                field_count,
                0,
                kind,
                TypeTag::from_raw(100),
                SharedStr::from(name),
                None,
                None,
                ArenaMap::empty(),
                None,
                ClassAttributes::default(),
                RustPayloadKind::None,
                hooks,
            );
        }
        Self { ptr, layout }
    }

    fn thin(&self) -> ThinPtr<ClassObject> {
        unsafe { ThinPtr::from_addr(self.ptr.cast()) }
    }
}

impl Drop for TestClassBox {
    fn drop(&mut self) {
        // Drop only the prefix `SharedStr` (`name`) and free the raw allocation
        // without running `ClassField` drops on zeroed dummy fields.
        let prefix = ptr::slice_from_raw_parts_mut(self.ptr.cast::<TombstoneObject>().as_ptr(), 0)
            as *mut ClassObject;
        unsafe {
            ptr::drop_in_place(&raw mut (*prefix).name);
            dealloc(self.ptr.as_ptr(), self.layout);
        }
    }
}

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
fn smol_string_shared_string_slice_and_bytes_sweep() {
    let mut worker = OSWorker::with_initial_heap_size(4, StackMaps::empty(), ptr::null(), 8 * 1024);

    // 1. Short string (<= 29 bytes) -> SmolStringObject (inline, zero off-heap alloc).
    let smol_val = worker.alloc_string("hello-smol");
    assert_eq!(smol_val.type_id(), tag::SMOL_STRING);
    assert_eq!(unsafe { read_string_str(smol_val) }, Some("hello-smol"));
    worker.set_global(0, smol_val);

    // 2. Long string (> 29 bytes) -> StringObject backed by SharedStr.
    let long_text = "x".repeat(64);
    let long_val = worker.alloc_string(&long_text);
    assert_eq!(long_val.type_id(), tag::STRING);
    let long_data_ptr = unsafe {
        (*(long_val.as_ptr_unchecked().cast::<StringObject>()))
            .as_str()
            .as_ptr()
    };
    worker.set_global(1, long_val);

    // 3. StringSliceObject owning a SharedStr directly.
    let backing = SharedStr::from("prefix-sliced-content-suffix-0123456789");
    let slice_val = worker.alloc_string_slice(backing, 7, 14, 14);
    assert_eq!(slice_val.type_id(), tag::STRING_SLICE);
    assert_eq!(
        unsafe { read_string_str(slice_val) },
        Some("sliced-content")
    );
    worker.set_global(2, slice_val);

    // 4. BytesObject wrapping ThinArc<[u8]>: non-moving data_ptr + drop on sweep.
    let bytes_arc = ThinArc::<[u8]>::from(&vec![0xABu8; 8192][..]);
    let bytes_data_ptr = bytes_arc.as_ptr();
    let bytes_val = worker.alloc_bytes_from_arc(bytes_arc);
    assert_eq!(bytes_val.type_id(), tag::BYTES);
    worker.set_global(3, bytes_val);

    // 5. Unreachable StringObject, StringSliceObject, and BytesObject get swept cleanly.
    let _dead_str = worker.alloc_string(&"dead-".repeat(20));
    let _dead_slice =
        worker.alloc_string_slice(SharedStr::from("dead-slice-backing-0123456789"), 0, 10, 10);
    let _dead_bytes = worker.alloc_bytes(&vec![0xCDu8; 4096]);

    // Force Stop-The-World GCs: first flip must relocate `smol_val` to the other semi-space.
    let smol_addr_before = worker.get_global(0).as_ptr_unchecked();
    worker.collect(0);
    assert_ne!(worker.get_global(0).as_ptr_unchecked(), smol_addr_before);
    worker.collect(0);

    // Live objects relocated in semi-space while keeping off-heap pointers intact!
    assert_eq!(
        unsafe { read_string_str(worker.get_global(0)) },
        Some("hello-smol")
    );
    let relocated_str = worker
        .get_global(1)
        .as_ptr_unchecked()
        .cast::<StringObject>();
    unsafe {
        assert_eq!((*relocated_str).as_str(), long_text.as_str());
        assert_eq!((*relocated_str).as_str().as_ptr(), long_data_ptr);
    }
    let relocated_slice = worker
        .get_global(2)
        .as_ptr_unchecked()
        .cast::<StringSliceObject>();
    unsafe {
        assert_eq!((*relocated_slice).as_str(), "sliced-content");
    }
    let relocated_bytes = worker
        .get_global(3)
        .as_ptr_unchecked()
        .cast::<BytesObject>();
    unsafe {
        assert_eq!((*relocated_bytes).len, 8192);
        assert_eq!((*relocated_bytes).data_ptr(), bytes_data_ptr);
    }

    // Drop roots and collect to exercise sweep of all live droppable objects.
    for i in 0..4 {
        worker.set_global(i, Value::NULL);
    }
    worker.collect(0);
}

#[test]
fn all_heap_layouts_survive_cheney_copy_and_tombstone_forwarding() {
    struct FlagDrop(Arc<AtomicBool>);
    impl Drop for FlagDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let mut worker =
        OSWorker::with_initial_heap_size(8, StackMaps::empty(), ptr::null(), 16 * 1024);

    // Array + ArrayStorage (including dead tail clearing).
    let arr_val = worker.alloc_array(4, None);
    let r_arr = worker.push_root(arr_val);
    let s0 = worker.alloc_string("arr-elem-zero-01234567890123456789");
    let r_s0 = worker.push_root(s0);
    let dead_tail_flag = Arc::new(AtomicBool::new(false));
    let dead_tail_handle = worker.alloc_rust_handle(None, FlagDrop(Arc::clone(&dead_tail_flag)));
    unsafe {
        let arr = worker
            .get_root(r_arr)
            .as_ptr_unchecked()
            .cast::<ArrayObject>();
        let storage = (*arr).ptr.unwrap();
        let data = ArrayStorageObject::data_ptr_raw(storage.addr().as_ptr().cast::<u8>());
        (*data.add(0)).store_pub(worker.get_root(r_s0));
        // Slot 1 is past `arr.len` (dead tail) — GC must null it out and drop the handle!
        (*data.add(1)).store_pub(dead_tail_handle);
        (*arr).len = 1;
    }
    worker.set_global(0, worker.get_root(r_arr));
    worker.pop_roots_to(0);

    // Map + MapEntries (with trailing u32 hashes) + MapIndex (cap > 8).
    let map_val = worker.alloc_map(16, None, None);
    let r_map = worker.push_root(map_val);
    let k_val = worker.alloc_string("map-key-01234567890123456789012345");
    let r_k = worker.push_root(k_val);
    let v_val = worker.alloc_string("map-val-smol");
    unsafe {
        let map = worker
            .get_root(r_map)
            .as_ptr_unchecked()
            .cast::<MapObject>();
        assert!(map.as_ref().unwrap().index.is_some());
        let entries = (*map).entries.unwrap();
        let cap = usize::try_from(*entries.as_ref().capacity()).unwrap();
        let records = MapEntriesObject::records_ptr_raw(entries.addr().as_ptr().cast::<u8>());
        let hashes = MapEntriesObject::hashes_ptr_raw(entries.addr().as_ptr().cast::<u8>(), cap);
        (*records.add(0)).key.store_pub(worker.get_root(r_k));
        (*records.add(0)).value.store_pub(v_val);
        *hashes.add(0) = 0x1234_5678;
        (*map).len = 1;
        (*map).used = 1;
    }
    worker.set_global(1, worker.get_root(r_map));
    worker.pop_roots_to(0);

    // Tuple + Cell + Closure + Future + BigInt.
    let cell_inner = worker.alloc_string("in-cell");
    let cell_val = worker.alloc_cell(cell_inner);
    let r_cell = worker.push_root(cell_val);
    let tup_val = worker.alloc_tuple(&[Value::int(7), worker.get_root(r_cell)]);
    worker.set_global(2, tup_val);

    let clo_val = worker.alloc_closure(
        EntryPoint::from_ptr(NonNull::dangling()),
        None,
        CalleeLayout::EMPTY,
        &[Value::int(99), worker.get_root(r_cell)],
    );
    worker.set_global(3, clo_val);
    worker.pop_roots_to(0);

    let fut_val = worker.alloc_future(0xABCD);
    let r_fut = worker.push_root(fut_val);
    let fut_res = worker.alloc_string("future-result-012345678901234567890");
    let r_fres = worker.push_root(fut_res);
    let fut_trace = worker.alloc_string("trace-str");
    unsafe {
        let fut = worker
            .get_root(r_fut)
            .as_ptr_unchecked()
            .cast::<FutureObject>();
        (*fut).value.store_pub(worker.get_root(r_fres));
        (*fut).trace = Some(fut_trace.as_object());
    }
    worker.set_global(4, worker.get_root(r_fut));
    worker.pop_roots_to(0);

    let bi_pos = worker.alloc_bigint_i128(i128::from(i64::MAX) + 1);
    worker.set_global(5, bi_pos);
    let bi_neg = worker.alloc_bigint_i128(-1);
    worker.set_global(6, bi_neg);

    // Run multiple GCs (also verifying shared references via TombstoneObject forwarding).
    worker.collect(0);
    worker.collect(0);

    assert!(
        dead_tail_flag.load(Ordering::SeqCst),
        "dead ArrayStorage tail slot must be cleared by GC and its RustInstance dropped"
    );

    // Verify Array.
    unsafe {
        let arr = worker
            .get_global(0)
            .as_ptr_unchecked()
            .cast::<ArrayObject>();
        assert_eq!((*arr).len, 1);
        let storage = (*arr).ptr.unwrap();
        let data = ArrayStorageObject::data_ptr_raw(storage.addr().as_ptr().cast::<u8>());
        assert_eq!(
            read_string_str((*data.add(0)).get_relaxed()),
            Some("arr-elem-zero-01234567890123456789")
        );
        assert!((*data.add(1)).get_relaxed().is_null());
    }

    // Verify Map + trailing hashes survived verbatim.
    unsafe {
        let map = worker.get_global(1).as_ptr_unchecked().cast::<MapObject>();
        assert_eq!((*map).len, 1);
        let entries = (*map).entries.unwrap();
        let cap = usize::try_from(*entries.as_ref().capacity()).unwrap();
        let records = MapEntriesObject::records_ptr_raw(entries.addr().as_ptr().cast::<u8>());
        let hashes = MapEntriesObject::hashes_ptr_raw(entries.addr().as_ptr().cast::<u8>(), cap);
        assert_eq!(
            read_string_str((*records.add(0)).key.get_relaxed()),
            Some("map-key-01234567890123456789012345")
        );
        assert_eq!(
            read_string_str((*records.add(0)).value.get_relaxed()),
            Some("map-val-smol")
        );
        assert_eq!(*hashes.add(0), 0x1234_5678);
    }

    // Verify Tuple & Closure share the SAME relocated CellObject (Tombstone forwarding!).
    unsafe {
        let tup_raw = worker.get_global(2).as_ptr_unchecked();
        let tup = ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(tup_raw.cast()));
        assert_eq!(*tup.as_ref().len(), 2);
        let tup_slots = TupleObject::data_ptr_raw(tup_raw);
        assert_eq!((*tup_slots.add(0)).value, Value::int(7));
        let cell_from_tup = (*tup_slots.add(1)).value;

        let clo_raw = worker.get_global(3).as_ptr_unchecked();
        let clo = ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(clo_raw.cast()));
        assert_eq!(*clo.as_ref().capture_count(), 2);
        let caps = ClosureObject::captures_ptr_raw(clo_raw);
        assert_eq!((*caps.add(0)).get_relaxed(), Value::int(99));
        let cell_from_clo = (*caps.add(1)).get_relaxed();

        assert_eq!(
            cell_from_tup, cell_from_clo,
            "TombstoneObject forwarding must preserve pointer identity for shared objects"
        );
    }

    // Verify Future.
    unsafe {
        let fut = worker
            .get_global(4)
            .as_ptr_unchecked()
            .cast::<FutureObject>();
        assert_eq!((*fut).task.load(Ordering::Relaxed), 0xABCD);
        assert_eq!(
            read_string_str((*fut).value.get_relaxed()),
            Some("future-result-012345678901234567890")
        );
        let trace_ptr = (*fut).trace.unwrap();
        let trace_smol = &*(trace_ptr.addr().as_ptr().cast::<SmolStringObject>());
        assert_eq!(trace_smol.as_str(), "trace-str");
    }

    // Verify BigInt two's-complement limbs.
    unsafe {
        let bi_pos_ptr = ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(
            worker.get_global(5).as_ptr_unchecked().cast(),
        ));
        assert_eq!(bi_pos_ptr.as_ref().limbs(), &[1u64 << 63, 0]);
        let bi_neg_ptr = ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(
            worker.get_global(6).as_ptr_unchecked().cast(),
        ));
        assert_eq!(bi_neg_ptr.as_ref().limbs(), &[u64::MAX]);
    }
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
                let text = if i % 2 == 0 {
                    format!("w-{tid}-{i:05}")
                } else {
                    format!("worker-long-string-{tid}-iter-{i:05}-padding")
                };
                let val = worker.alloc_string(&text);
                if i % 73 == 0 {
                    worker.set_global(tid, val);
                }
                if i % 17 == 0 {
                    if rooted.len() == 16 {
                        worker.pop_roots_to(0);
                        rooted.clear();
                    }
                    let slot = worker.push_root(val);
                    rooted.push((slot, text));
                }
                if i % 50 == 0 {
                    let _oversized = worker.alloc_array_storage(1300);
                }
                if i % 10 == 0 {
                    for &(slot, ref expected) in &rooted {
                        let v = worker.get_root(slot);
                        assert!(v.is_string());
                        let got = unsafe { read_string_str(v) }.unwrap();
                        assert_eq!(got, expected.as_str());
                    }
                }
            }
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

    let spinner = thread::spawn(move || {
        let mut worker = OSWorker::new(rt_spinner);
        let pinned = worker.alloc_string("spinner-live-root");
        let r_pinned = worker.push_root(pinned);
        worker.enter_native();
        started_spinner.wait();
        worker.exit_native();

        while !done_spinner.load(Ordering::Relaxed) {
            iters_spinner.fetch_add(1, Ordering::Relaxed);
            #[allow(clippy::cast_possible_wrap)]
            let limit_signed = worker.stack_limit_atomic().load(Ordering::Relaxed) as isize;
            if limit_signed < 0 {
                polls_spinner.fetch_add(1, Ordering::Relaxed);
                worker.poll_safepoint();
            }
        }

        let v = worker.get_root(r_pinned);
        assert!(v.is_string());
        assert_eq!(unsafe { read_string_str(v) }, Some("spinner-live-root"));
    });

    let mut gc_worker = OSWorker::new(Arc::clone(&runtime));
    gc_worker.enter_native();
    started.wait();
    gc_worker.exit_native();

    let start_time = Instant::now();
    for _ in 0..50 {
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

    unsafe extern "C" fn rust_drop(data: *mut c_void) {
        let flag = unsafe { &*data.cast::<AtomicBool>() };
        flag.store(true, Ordering::SeqCst);
        OWNED_DROPPED_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn instance_cleanup(worker: *mut c_void, inst_raw: *mut u8) {
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let hdr = unsafe { *(inst_raw.cast::<ObjectHeader>()) };
        assert_eq!(hdr.layout, ObjectLayout::Instance);

        let slots = unsafe { InstanceObject::slots_ptr_raw(inst_raw) };
        let str_val = unsafe { (*slots.add(0)).get_relaxed() };
        let owned_val = unsafe { (*slots.add(1)).get_relaxed() };
        let bytes_val = unsafe { (*slots.add(2)).get_relaxed() };

        // Slot 0: shared live string must be valid in to-space (not a tombstone).
        assert!(str_val.is_string());
        let s_hdr = unsafe { *(str_val.as_ptr_unchecked().cast::<ObjectHeader>()) };
        assert_ne!(s_hdr.layout, ObjectLayout::Tombstone);
        assert_eq!(
            unsafe { read_string_str(str_val) },
            Some("shared-live-string-longer-than-29-bytes")
        );

        // Slot 1: THIS instance's RustInstanceObject must NOT have been dropped before cleanup ran!
        assert_eq!(owned_val.type_id(), tag::RUST_INSTANCE);
        let ri = unsafe {
            ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                owned_val.as_ptr_unchecked().cast(),
            ))
        };
        assert_eq!(
            unsafe { ri.as_ref() }.header().layout,
            ObjectLayout::RustInstance
        );
        let dropped_flag = unsafe { &*ri.as_ref().payload().data.cast::<AtomicBool>() };
        assert!(
            !dropped_flag.load(Ordering::SeqCst),
            "RustInstanceObject referenced by cleanup instance must not be dropped before cleanup_fn"
        );

        // Slot 2: BytesObject backing must still be readable!
        assert_eq!(bytes_val.type_id(), tag::BYTES);
        let b_obj = bytes_val.as_ptr_unchecked().cast::<BytesObject>();
        assert_eq!(unsafe { (*b_obj).as_slice() }, b"cleanup-bytes-payload");

        CLEANUP_SAW_VALID_FIELDS.fetch_add(1, Ordering::SeqCst);
        let run_idx = CLEANUP_RUNS.fetch_add(1, Ordering::SeqCst);
        // Trigger a nested GC inside the first cleanup hook to verify the second
        // queued cleanup instance stays rooted and gets relocated cleanly!
        if run_idx == 0 {
            w.collect(0);
        }
    }

    let cleanup_class = TestClassBox::new(
        "CleanupResource",
        3,
        ClassKind::empty(),
        ClassHooks {
            cleanup: Some(instance_cleanup),
            ..ClassHooks::default()
        },
    );

    OWNED_DROPPED_COUNT.store(0, Ordering::SeqCst);
    CLEANUP_RUNS.store(0, Ordering::SeqCst);
    CLEANUP_SAW_VALID_FIELDS.store(0, Ordering::SeqCst);

    let flags = [AtomicBool::new(false), AtomicBool::new(false)];
    let mut worker =
        OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 16 * 1024);

    let shared_str = worker.alloc_string("shared-live-string-longer-than-29-bytes");
    let r_shared = worker.push_root(shared_str);

    let mark_before_pair = worker.root_mark();
    for flag in &flags {
        let inst = unsafe { worker.alloc_instance(cleanup_class.thin()) };
        let r_inst = worker.push_root(inst);
        let owned = unsafe {
            worker.alloc_rust_instance(
                None,
                (&raw const *flag).cast_mut().cast::<c_void>(),
                Some(rust_drop),
                &[],
            )
        };
        let r_owned = worker.push_root(owned);
        let bytes = worker.alloc_bytes(b"cleanup-bytes-payload");
        let cur_inst_raw = worker.get_root(r_inst).as_ptr_unchecked();
        let cur_str = worker.get_root(r_shared);
        let cur_owned = worker.get_root(r_owned);
        unsafe {
            let slots = InstanceObject::slots_ptr_raw(cur_inst_raw);
            (*slots.add(0)).store_pub(cur_str);
            (*slots.add(1)).store_pub(cur_owned);
            (*slots.add(2)).store_pub(bytes);
        }
        worker.pop_roots_to(r_owned);
    }

    // Drop roots to both instances simultaneously, then run GC!
    worker.pop_roots_to(mark_before_pair);
    worker.collect(0);
    assert_eq!(CLEANUP_RUNS.load(Ordering::SeqCst), 2);
    assert_eq!(CLEANUP_SAW_VALID_FIELDS.load(Ordering::SeqCst), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 0);

    // Next GC reclaims the finalized instances and drops their RustInstanceObjects,
    // without ever re-running cleanup_fn!
    worker.collect(0);
    assert_eq!(CLEANUP_RUNS.load(Ordering::SeqCst), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 2);
    assert!(flags[0].load(Ordering::SeqCst));
    assert!(flags[1].load(Ordering::SeqCst));

    worker.pop_roots_to(0);
}
