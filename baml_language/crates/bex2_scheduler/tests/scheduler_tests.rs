//! Comprehensive unit & stress tests for `bex2_scheduler`:
//! - Guard-paged `BexTaskStack`s and bounded `StackPool`
//! - `ChaseLevDeque` multi-thread push/pop/batch-steal conservation
//! - Pooled refcounted `WaiterNode`s & `FutureObject` lock-free settlement
//! - `CancelToken` DAG propagation
//! - `SemaphoreCoordinator` single & multi-semaphore atomic admission
//! - GC-relocation-invariant `AtomicLockTable` identity IDs
//! - `AArch64` naked `enter_task`, `baml_rt_yield`, `baml_rt_sleep`, `baml_rt_io_wait`,
//!   `wake_task_from_io`, and `TelemetryHooks`

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use bex2_heap::{OSWorker, Runtime, StackMaps};
use bex2_heap_types::{
    layout::{FUTURE_CANCELLED, FUTURE_PENDING, FUTURE_READY},
    object::{ClassObject, FutureObject, InstanceObject},
    value::{ObjectHeader, Value, tag},
};
use bex2_scheduler::{
    AwaitAnyGroup, BexTask, BexTaskStack, CancelTokenInner, ChaseLevDeque, DEQUE_CAPACITY,
    MAX_POOLED_STACKS, RUNTIME_STACK_RESERVE, Scheduler, StackPool, TelemetryHooks,
    WAITER_KIND_AWAIT_ANY, WAITER_KIND_SINGLE, WaiterPool, baml_rt_future_id, baml_rt_io_wait,
    baml_rt_semaphore_admit, baml_rt_semaphore_new, baml_rt_semaphore_permit,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_yield, bex2_rust_closure_trampoline,
    extract_atomic_key_ids, future_read_settled, future_settle, future_status,
    future_try_push_waiter, instance_identity_id, task_await_future, task_spawn_simple, task_yield,
    wake_task_from_io,
};

#[test]
fn task_stack_guard_page_and_bounded_pool() {
    let pool = StackPool::new(128 * 1024);
    let mut stacks = Vec::new();
    for _ in 0..(MAX_POOLED_STACKS + 32) {
        let s = pool.acquire_task_stack();
        assert_eq!(s.usable_size(), 128 * 1024);
        assert_eq!((s.stack_hi() as usize) % 16, 0);
        assert_eq!(
            s.stack_limit() as usize,
            (s.stack_lo() as usize) + RUNTIME_STACK_RESERVE
        );
        assert!(s.guard_size() >= 4096);
        assert_eq!(
            s.stack_lo() as usize,
            (s.guard_base() as usize) + s.guard_size()
        );
        stacks.push(s);
    }

    // Releasing more than MAX_POOLED_STACKS caps the pool at MAX_POOLED_STACKS.
    for s in stacks {
        pool.release(s);
    }
    assert_eq!(pool.pooled_count(), MAX_POOLED_STACKS);

    // Main stack (8 MiB) is never pooled on release.
    let main_s = pool.allocate_main_stack();
    assert_eq!(main_s.usable_size(), 8 * 1024 * 1024);
    pool.release(main_s);
    assert_eq!(pool.pooled_count(), MAX_POOLED_STACKS);

    // Explicitly verify direct BexTaskStack allocation & drop.
    let direct = BexTaskStack::allocate(64 * 1024);
    assert!(direct.usable_size() >= 64 * 1024);
}

#[test]
fn chase_lev_deque_multithreaded_steal_conservation() {
    const TOTAL: usize = 8_000;
    const THIEVES: usize = 4;

    let victim = Arc::new(ChaseLevDeque::<usize>::new());
    let done = Arc::new(AtomicBool::new(false));
    let stolen_sum = Arc::new(AtomicUsize::new(0));
    let stolen_count = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(THIEVES + 1));

    let mut handles = Vec::new();
    for _ in 0..THIEVES {
        let v = Arc::clone(&victim);
        let d = Arc::clone(&done);
        let s_sum = Arc::clone(&stolen_sum);
        let s_cnt = Arc::clone(&stolen_count);
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let local = ChaseLevDeque::<usize>::new();
            b.wait();
            loop {
                if let Some(p) = local.pop_bottom().or_else(|| {
                    v.steal_half_into(&local, |overflow| {
                        s_sum.fetch_add(overflow as usize, Ordering::Relaxed);
                        s_cnt.fetch_add(1, Ordering::Relaxed);
                    })
                }) {
                    s_sum.fetch_add(p as usize, Ordering::Relaxed);
                    s_cnt.fetch_add(1, Ordering::Relaxed);
                } else if d.load(Ordering::Acquire) {
                    if let Some(p) = local.pop_bottom().or_else(|| v.steal_one()) {
                        s_sum.fetch_add(p as usize, Ordering::Relaxed);
                        s_cnt.fetch_add(1, Ordering::Relaxed);
                    } else {
                        break;
                    }
                } else {
                    thread::yield_now();
                }
            }
        }));
    }

    barrier.wait();
    let mut owner_sum = 0usize;
    let mut owner_count = 0usize;
    let mut spilled = Vec::new();

    for i in 1..=TOTAL {
        let ptr = i as *mut usize;
        if let Err(unpushed) = victim.push_bottom(ptr) {
            victim.spill_half(&mut spilled);
            spilled.push(unpushed);
        }
        if i % 3 == 0
            && let Some(p) = victim.pop_bottom()
        {
            owner_sum += p as usize;
            owner_count += 1;
        }
    }
    while let Some(p) = victim.pop_bottom() {
        owner_sum += p as usize;
        owner_count += 1;
    }
    for p in spilled {
        owner_sum += p as usize;
        owner_count += 1;
    }
    done.store(true, Ordering::Release);

    for h in handles {
        h.join().unwrap();
    }

    let total_count = owner_count + stolen_count.load(Ordering::Acquire);
    let total_sum = owner_sum + stolen_sum.load(Ordering::Acquire);
    let expected_sum = TOTAL * (TOTAL + 1) / 2;
    assert_eq!(total_count, TOTAL);
    assert_eq!(total_sum, expected_sum);
    assert_eq!(DEQUE_CAPACITY, 256);
}

#[test]
fn future_object_and_waiter_node_refcounting_await_any_no_uaf() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let pool = WaiterPool::new();

    // Allocate 2 pending FutureObjects.
    let f1_val = worker.alloc_future(101);
    let f2_val = worker.alloc_future(102);
    let f1 = f1_val.as_ptr_unchecked().cast::<FutureObject>();
    let f2 = f2_val.as_ptr_unchecked().cast::<FutureObject>();

    // Register an AwaitAnyGroup across both futures.
    let fake_task = 0x1000usize as *mut BexTask;
    let group = AwaitAnyGroup::allocate(fake_task, 7);
    unsafe { (*group).add_ref() };
    let n1 = pool.acquire(WAITER_KIND_AWAIT_ANY, group as usize, 0);
    unsafe { (*group).add_ref() };
    let n2 = pool.acquire(WAITER_KIND_AWAIT_ANY, group as usize, 1);

    unsafe {
        assert!(future_try_push_waiter(f1, n1).is_ok());
        assert!(future_try_push_waiter(f2, n2).is_ok());
    }

    // Settle f2 first -> winner is index 1, wakes fake_task ONCE!
    let mut woken = Vec::new();
    let settled = unsafe {
        future_settle(
            f2,
            FUTURE_READY,
            Value::int(999),
            Value::NULL,
            &pool,
            |t, g| {
                woken.push((t, g));
            },
        )
    };
    assert!(settled);
    assert_eq!(woken, vec![(fake_task, 7)]);
    assert_eq!(unsafe { (*group).winner() }, Some(1));

    // Waiting task wakes early and drops its refs on n1, n2, and group BEFORE f1 settles!
    unsafe {
        pool.release(n1);
        pool.release(n2);
        AwaitAnyGroup::release(group);
    }

    // Later, loser f1 settles — n1 and group MUST still be alive (no UAF!) and MUST NOT wake again!
    woken.clear();
    let settled_f1 = unsafe {
        future_settle(
            f1,
            FUTURE_CANCELLED,
            Value::NULL,
            Value::NULL,
            &pool,
            |t, g| {
                woken.push((t, g));
            },
        )
    };
    assert!(settled_f1);
    assert!(woken.is_empty(), "loser settlement must not double-wake");

    assert_eq!(unsafe { future_status(f2) }, FUTURE_READY);
    assert_eq!(unsafe { future_status(f1) }, FUTURE_CANCELLED);
    let (st, v, _) = unsafe { future_read_settled(f2) };
    assert_eq!(st, FUTURE_READY);
    assert_eq!(v, Value::int(999));

    // Pushing onto an already-settled future returns Err.
    let late_node = pool.acquire(WAITER_KIND_SINGLE, fake_task as usize, 1);
    assert!(unsafe { future_try_push_waiter(f2, late_node) }.is_err());
    unsafe {
        pool.release(late_node);
        pool.release(late_node);
    }
    assert_eq!(unsafe { future_status(f2) }, FUTURE_READY);
    assert_ne!(unsafe { future_status(f2) }, FUTURE_PENDING);
}

#[test]
fn cancel_token_dag_is_one_directional_and_cascades() {
    let parent = CancelTokenInner::new();
    let other = CancelTokenInner::new();
    let combined = CancelTokenInner::any(&[Arc::clone(&parent), Arc::clone(&other)]);
    let leaf = CancelTokenInner::new();
    CancelTokenInner::link_child(&combined, &leaf);

    // Cancelling child does NOT affect parents.
    let child_only = CancelTokenInner::any(&[Arc::clone(&parent)]);
    let mut wakes = Vec::new();
    assert!(child_only.fire(&mut wakes));
    assert!(!child_only.fire(&mut wakes)); // idempotent
    assert!(child_only.is_cancelled());
    assert!(!parent.is_cancelled());
    assert!(!combined.is_cancelled());

    // Cancelling `other` cascades to `combined` and `leaf`, leaving `parent` untouched.
    assert!(other.fire(&mut wakes));
    assert!(other.is_cancelled());
    assert!(combined.is_cancelled());
    assert!(leaf.is_cancelled());
    assert!(!parent.is_cancelled());
}

#[test]
fn atomic_lock_identity_survives_moving_cheney_gc() {
    static TEST_CLASS: ClassObject = ClassObject {
        header: ObjectHeader::new(tag::CLASS),
        name_ptr: b"Account".as_ptr(),
        name_len: 7,
        package_ptr: b"test".as_ptr(),
        package_len: 4,
        field_count: 1,
        generic_count: 0,
        is_enum: 0,
        has_cleanup: 0,
        is_panic: 0,
        json_omit_nulls: 0,
        _pad: 0,
        fields_ptr: ptr::null(),
        cleanup_fn: None,
        from_json_fn: None,
        to_json_fn: None,
        eq_fn: None,
        to_string_fn: None,
        variants_ptr: ptr::null(),
        variant_count: 0,
    };

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);

    let inst_a = unsafe { worker.alloc_instance(&raw const TEST_CLASS) };
    let r_a = worker.push_root(inst_a);
    let inst_b = unsafe { worker.alloc_instance(&raw const TEST_CLASS) };
    let r_b = worker.push_root(inst_b);
    let inst_a = worker.get_root(r_a);
    let inst_b = worker.get_root(r_b);

    let id_a_before = unsafe {
        instance_identity_id(
            inst_a.as_ptr_unchecked().cast::<InstanceObject>(),
            &rt.heap,
            sched.atomic_locks.identity_counter(),
        )
    };
    let id_b_before = unsafe {
        instance_identity_id(
            inst_b.as_ptr_unchecked().cast::<InstanceObject>(),
            &rt.heap,
            sched.atomic_locks.identity_counter(),
        )
    };
    assert_ne!(id_a_before, 0);
    assert_ne!(id_b_before, 0);
    assert_ne!(id_a_before, id_b_before);

    // Force a Cheney semi-space flip relocating both instances!
    let addr_a_before = worker.get_root(r_a).payload.0;
    worker.collect(0);
    let inst_a_after = worker.get_root(r_a);
    assert_ne!(
        inst_a_after.payload.0, addr_a_before,
        "Cheney GC must relocate across semi-spaces"
    );
    // Run several more GC cycles to verify multi-cycle preservation.
    for _ in 0..4 {
        worker.collect(0);
    }
    let inst_a_after = worker.get_root(r_a);
    let inst_b_after = worker.get_root(r_b);

    // 27-bit identity IDs MUST remain identical after relocation!
    let ids_a = extract_atomic_key_ids(
        inst_a_after,
        &rt.heap,
        sched.atomic_locks.identity_counter(),
    );
    let ids_b = extract_atomic_key_ids(
        inst_b_after,
        &rt.heap,
        sched.atomic_locks.identity_counter(),
    );
    assert_eq!(ids_a, vec![id_a_before]);
    assert_eq!(ids_b, vec![id_b_before]);

    sched.detach();
}

#[cfg(target_arch = "aarch64")]
#[test]
fn root_task_yield_sleep_io_wait_and_telemetry_hooks() {
    static TELEM_SPAWN: AtomicUsize = AtomicUsize::new(0);
    static TELEM_PARK: AtomicUsize = AtomicUsize::new(0);
    static TELEM_RESUME: AtomicUsize = AtomicUsize::new(0);
    static TELEM_GC: AtomicUsize = AtomicUsize::new(0);

    fn on_spawn(_: *mut BexTask, _: *mut BexTask) {
        TELEM_SPAWN.fetch_add(1, Ordering::Relaxed);
    }
    fn on_park(_: *mut BexTask) {
        TELEM_PARK.fetch_add(1, Ordering::Relaxed);
    }
    fn on_resume(_: *mut BexTask) {
        TELEM_RESUME.fetch_add(1, Ordering::Relaxed);
    }
    fn on_gc(_: u64, _: u64, _: bex2_heap::GcStats) {
        TELEM_GC.fetch_add(1, Ordering::Relaxed);
    }

    // Trampoline running on the 8 MiB root BexTaskStack that exercises:
    // 1. `baml_rt_yield`
    // 2. `baml_rt_sleep(10ms)`
    // 3. `baml_rt_io_wait` woken from an external OS thread via `wake_task_from_io`
    // 4. Explicit GC triggering `on_gc_complete`
    static IO_RESULT: AtomicI64 = AtomicI64::new(0);

    unsafe extern "C" fn test_root_trampoline(
        worker: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) {
        // 1. Cooperative yield across SwitchFrame.
        unsafe { baml_rt_yield() };

        // 2. Sleep 15ms via scheduler timer heap.
        let t0 = Instant::now();
        let delay = Value::int(15_000_000); // 15 ms in ns
        unsafe { baml_rt_sleep(delay.header.0, delay.payload.0, 0) };
        assert!(
            t0.elapsed() >= Duration::from_millis(10),
            "sleep returned too early: {:?}",
            t0.elapsed()
        );

        // 3. Exercise Phase 3 `baml_rt_io_wait` + `wake_task_from_io` from a background thread!
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let task_ptr = w.header.current_task.cast::<BexTask>();
        let task_gen = unsafe { (*task_ptr).generation(Ordering::Acquire) };
        let rt_ptr = Arc::as_ptr(&w.runtime) as usize;
        let task_addr = task_ptr as usize;
        unsafe { (*task_ptr).io_notified.store(false, Ordering::Release) };

        let waker_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            IO_RESULT.store(42, Ordering::Release);
            unsafe {
                wake_task_from_io(
                    rt_ptr as *const Runtime,
                    task_addr as *mut BexTask,
                    task_gen,
                );
            }
        });
        unsafe { baml_rt_io_wait(0xDEAD, 0) };
        waker_thread.join().unwrap();
        assert_eq!(IO_RESULT.load(Ordering::Acquire), 42);

        // 4. Trigger GC while on root BexTaskStack.
        w.collect(0);

        unsafe { *out = Value::int(777) };
    }

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    sched.set_telemetry_hooks(TelemetryHooks {
        on_worker_idle: None,
        on_task_spawn: Some(on_spawn),
        on_task_park: Some(on_park),
        on_task_resume: Some(on_resume),
        on_gc_complete: Some(on_gc),
    });

    // Verify lazy worker startup: 0 background threads before any spawn!
    assert!(!sched.workers_spawned());

    let res = unsafe { sched.run_root_task(&mut worker, test_root_trampoline, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(777));
    assert!(TELEM_PARK.load(Ordering::Acquire) >= 2);
    assert!(TELEM_RESUME.load(Ordering::Acquire) >= 3);
    assert!(TELEM_GC.load(Ordering::Acquire) >= 1);

    sched.detach();
}

// ============================================================================
// Adversarial Remediation Regression Tests
// ============================================================================

#[test]
fn cancel_token_link_child_cascades_when_parent_already_cancelled() {
    let parent = CancelTokenInner::new();
    let child = CancelTokenInner::new();
    let grandchild = CancelTokenInner::new();

    let fake_task = 0x2000usize as *mut BexTask;
    assert!(!grandchild.register_task(fake_task, 9));
    CancelTokenInner::link_child(&child, &grandchild);

    // Cancel `parent` BEFORE linking `child`.
    let mut initial_wakes = Vec::new();
    assert!(parent.fire(&mut initial_wakes));
    assert!(initial_wakes.is_empty());
    assert!(!child.is_cancelled());
    assert!(!grandchild.is_cancelled());

    // Linking `child` under an already-cancelled `parent` MUST cascade through
    // `child -> grandchild` and return `grandchild`'s registered `(task, gen)`!
    let cascade_wakes = CancelTokenInner::link_child(&parent, &child);
    assert!(child.is_cancelled());
    assert!(grandchild.is_cancelled());
    assert_eq!(cascade_wakes, vec![(fake_task, 9)]);
}

#[test]
fn future_id_is_invariant_across_settlement_and_gc_relocation() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let pool = WaiterPool::new();

    let f1 = worker.alloc_future(0x1_0000_0001);
    let r1 = worker.push_root(f1);
    let f2 = worker.alloc_future(0x1_0000_0002);
    let r2 = worker.push_root(f2);
    let f1 = worker.get_root(r1);
    let f2 = worker.get_root(r2);

    let id1_pending = unsafe { baml_rt_future_id(f1.header.0, f1.payload.0) };
    let id2_pending = unsafe { baml_rt_future_id(f2.header.0, f2.payload.0) };
    assert_ne!(id1_pending, 0);
    assert_ne!(id2_pending, 0);
    assert_ne!(id1_pending, id2_pending);

    // Relocate across Cheney GC while still pending.
    let addr1_before = worker.get_root(r1).payload.0;
    worker.collect(0);
    let f1_moved = worker.get_root(r1);
    assert_ne!(f1_moved.payload.0, addr1_before);
    assert_eq!(
        unsafe { baml_rt_future_id(f1_moved.header.0, f1_moved.payload.0) },
        id1_pending
    );

    // Settle f1 (clears `task_ptr` to 0): ID must remain unchanged!
    let fut1_ptr = f1_moved.as_ptr_unchecked().cast::<FutureObject>();
    assert!(unsafe {
        future_settle(
            fut1_ptr,
            FUTURE_READY,
            Value::int(123),
            Value::NULL,
            &pool,
            |_, _| {},
        )
    });
    assert_eq!(
        unsafe { baml_rt_future_id(f1_moved.header.0, f1_moved.payload.0) },
        id1_pending
    );

    // Relocate across multiple Cheney GCs AFTER settlement: ID must remain invariant!
    for _ in 0..4 {
        worker.collect(0);
    }
    let f1_final = worker.get_root(r1);
    let f2_final = worker.get_root(r2);
    assert_eq!(
        unsafe { baml_rt_future_id(f1_final.header.0, f1_final.payload.0) },
        id1_pending
    );
    assert_eq!(
        unsafe { baml_rt_future_id(f2_final.header.0, f2_final.payload.0) },
        id2_pending
    );
}

#[test]
fn atomic_lock_table_release_all_cleans_queued_tickets_and_static_instance_does_not_write_rodata() {
    // Non-heap InstanceObject (simulating read-only `.rodata` memory).
    static STATIC_CLS: ClassObject = ClassObject {
        header: ObjectHeader::new(tag::CLASS),
        name_ptr: b"StaticKey".as_ptr(),
        name_len: 9,
        package_ptr: b"test".as_ptr(),
        package_len: 4,
        field_count: 0,
        generic_count: 0,
        is_enum: 0,
        has_cleanup: 0,
        is_panic: 0,
        json_omit_nulls: 0,
        _pad: 0,
        fields_ptr: ptr::null(),
        cleanup_fn: None,
        from_json_fn: None,
        to_json_fn: None,
        eq_fn: None,
        to_string_fn: None,
        variants_ptr: ptr::null(),
        variant_count: 0,
    };

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);
    let mut static_inst = InstanceObject {
        header: ObjectHeader::new(tag::INSTANCE),
        class: &raw const STATIC_CLS,
        slots: [],
    };
    let id1 = unsafe {
        instance_identity_id(
            &raw mut static_inst,
            &rt.heap,
            sched.atomic_locks.identity_counter(),
        )
    };
    let id2 = unsafe {
        instance_identity_id(
            &raw mut static_inst,
            &rt.heap,
            sched.atomic_locks.identity_counter(),
        )
    };
    assert_ne!(id1, 0);
    assert_eq!(id1, id2);
    assert_eq!(
        static_inst.header.payload_27(),
        0,
        "non-heap instance header must never be mutated"
    );

    // Queue task_b and task_c behind task_a on key `id1`; terminate task_b abnormally
    // while its ticket is still queued, then release task_a -> task_c MUST be granted!
    let task_a = 0x3000usize as *mut BexTask;
    let task_b = 0x3100usize as *mut BexTask;
    let task_c = 0x3200usize as *mut BexTask;

    assert!(sched.atomic_locks.enter(task_a, 1, &[id1]).is_none());
    let ticket_b = sched
        .atomic_locks
        .enter(task_b, 2, &[id1])
        .expect("task_b must wait");
    let ticket_c = sched
        .atomic_locks
        .enter(task_c, 3, &[id1])
        .expect("task_c must wait");

    // Abnormal termination of task_b must cancel & remove ticket_b from waiters.
    let _ = sched.atomic_locks.release_all_for_task(task_b);
    assert!(ticket_b.cancelled.load(Ordering::Acquire));

    // Releasing task_a must skip cancelled task_b and immediately grant & wake task_c!
    let wakes = sched.atomic_locks.exit(task_a, &[id1]);
    assert_eq!(wakes, vec![(task_c, 3)]);
    assert!(sched.atomic_locks.is_granted(&ticket_c));

    sched.detach();
}

#[cfg(target_arch = "aarch64")]
#[test]
fn gc_reclaimed_permit_wakes_parked_semaphore_waiter() {
    static WRAPPER_CLASS: ClassObject = ClassObject {
        header: ObjectHeader::new(tag::CLASS),
        name_ptr: b"Wrapper".as_ptr(),
        name_len: 7,
        package_ptr: b"baml.sync".as_ptr(),
        package_len: 9,
        field_count: 1,
        generic_count: 0,
        is_enum: 0,
        has_cleanup: 0,
        is_panic: 0,
        json_omit_nulls: 0,
        _pad: 0,
        fields_ptr: ptr::null(),
        cleanup_fn: None,
        from_json_fn: None,
        to_json_fn: None,
        eq_fn: None,
        to_string_fn: None,
        variants_ptr: ptr::null(),
        variant_count: 0,
    };

    static WAITER_PARKED: AtomicBool = AtomicBool::new(false);
    static WAITER_WOKE: AtomicBool = AtomicBool::new(false);

    #[unsafe(naked)]
    unsafe extern "C" fn bridge_wait_permit(
        _worker: *mut OSWorker,
        _held_hdr: usize,
        _held_pay: usize,
        _shielded: usize,
    ) -> *mut OSWorker {
        core::arch::naked_asm!(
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
            "bl {wait_fn}",
            "ldr x9, [sp, #32]",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #80",
            "ret",
            ANCHOR_HEAD_OFF = const bex2_heap_types::layout::OS_WORKER_ANCHOR_HEAD_OFFSET,
            wait_fn = sym baml_rt_semaphore_wait_permit,
        );
    }

    unsafe extern "C" fn waiter_child(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        // Read shared semaphore from global slot 0 and request a permit (will queue).
        let sem_val = unsafe { (&*worker).get_global(0) };
        let mut held = Value::NULL;
        unsafe {
            baml_rt_semaphore_admit(worker, sem_val.header.0, sem_val.payload.0, &raw mut held);
        }
        WAITER_PARKED.store(true, Ordering::Release);
        // Park waiting on `held` until GC reclaims the root task's leaked `Permit`!
        worker = unsafe { bridge_wait_permit(worker, held.header.0, held.payload.0, 0) };
        WAITER_WOKE.store(true, Ordering::Release);
        unsafe { *out = Value::int(555) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        // 1. Create capacity-1 Semaphore and root it in global slot 0.
        let mut sem_val = Value::NULL;
        unsafe {
            baml_rt_semaphore_new(
                worker,
                &raw const WRAPPER_CLASS,
                ptr::null(),
                1,
                &raw mut sem_val,
            );
            (&mut *worker).set_global(0, sem_val);
        }

        // 2. Acquire the sole permit and keep it rooted in global slot 2 ONLY until
        //    `waiter_child` has queued on the exhausted semaphore (so even under
        //    `BAML_GC_STRESS=1`, `permit1` is reclaimed AFTER `waiter_child` parks).
        {
            let sem_live = unsafe { (&*worker).get_global(0) };
            let mut held1 = Value::NULL;
            let mut permit1 = Value::NULL;
            unsafe {
                baml_rt_semaphore_admit(
                    worker,
                    sem_live.header.0,
                    sem_live.payload.0,
                    &raw mut held1,
                );
                baml_rt_semaphore_permit(
                    worker,
                    &raw const WRAPPER_CLASS,
                    held1.header.0,
                    held1.payload.0,
                    &raw mut permit1,
                );
                (&mut *worker).set_global(2, permit1);
            }
        }

        // 3. Spawn child task that blocks on the exhausted semaphore.
        let clo = unsafe {
            (&mut *worker).alloc_closure(
                bex2_rust_closure_trampoline as *const u8,
                waiter_child as *const u8,
                0,
                &[],
            )
        };
        let (w1, child_fut) = unsafe { task_spawn_simple(worker, clo) };
        worker = w1;
        unsafe { (&mut *worker).set_global(1, child_fut) };

        // Yield until child has queued on the semaphore.
        while !WAITER_PARKED.load(Ordering::Acquire) {
            worker = unsafe { task_yield(worker) };
        }
        // Give child one more scheduling turn to enter `TASK_PARKED`.
        worker = unsafe { task_yield(worker) };

        // 4. Drop the last root to `permit1` (WITHOUT calling `Permit.release()`) and
        //    force Stop-The-World Cheney GC so `drop_permit_guard` runs AFTER STW
        //    resumes and wakes `waiter_child`!
        unsafe {
            (&mut *worker).set_global(2, Value::NULL);
            (&mut *worker).collect(0);
        }

        // 5. Await child future — previously deadlocked forever because `drop_permit_guard`
        //    discarded `wakes`!
        let fut_live = unsafe { (&*worker).get_global(1) };
        let (w2, res) = unsafe { task_await_future(worker, fut_live, false) };
        worker = w2;
        assert!(WAITER_WOKE.load(Ordering::Acquire));
        unsafe { *out = res };
        worker
    }

    WAITER_PARKED.store(false, Ordering::SeqCst);
    WAITER_WOKE.store(false, Ordering::SeqCst);

    let rt = Runtime::new(3, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    let res = unsafe { sched.run_rust_root_task(&mut worker, root_body, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(555));
    sched.detach();
}

#[test]
fn io_wait_dekker_stress_never_loses_wakeup() {
    use std::sync::atomic::AtomicUsize;

    const ITERS: usize = 2_000;
    static COMPLETED: AtomicUsize = AtomicUsize::new(0);
    static GO: AtomicUsize = AtomicUsize::new(0);
    static DONE: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn root_body(
        worker: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) {
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let task_ptr = w.header.current_task.cast::<BexTask>();
        let task_gen = unsafe { (*task_ptr).generation(Ordering::Acquire) };
        let rt_ptr = Arc::as_ptr(&w.runtime) as usize;
        let task_addr = task_ptr as usize;

        // Dedicated OS waker thread tightly racing `wake_task_from_io` against `baml_rt_io_wait`
        // (exercises the ARM64 Dekker store/load race between `TASK_PARKING` and `io_notified`).
        let waker = thread::spawn(move || {
            let mut last_seen = 0usize;
            while !DONE.load(Ordering::Acquire) {
                let cur = GO.load(Ordering::Acquire);
                if cur > last_seen {
                    last_seen = cur;
                    unsafe {
                        wake_task_from_io(
                            rt_ptr as *const Runtime,
                            task_addr as *mut BexTask,
                            task_gen,
                        );
                    }
                } else {
                    std::hint::spin_loop();
                }
            }
        });

        for iter in 1..=ITERS {
            // Re-read current worker/task pointer in case task migrated across OS workers.
            unsafe { (*task_ptr).io_notified.store(false, Ordering::SeqCst) };
            GO.store(iter, Ordering::Release);
            unsafe { baml_rt_io_wait(0, 0) };
            COMPLETED.fetch_add(1, Ordering::Relaxed);
        }

        DONE.store(true, Ordering::Release);
        waker.join().unwrap();
        unsafe { *out = Value::int(i64::try_from(ITERS).unwrap()) };
    }

    COMPLETED.store(0, Ordering::SeqCst);
    GO.store(0, Ordering::SeqCst);
    DONE.store(false, Ordering::SeqCst);

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    let res = unsafe { sched.run_root_task(&mut worker, root_body, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res, Value::int(i64::try_from(ITERS).unwrap()));
    assert_eq!(COMPLETED.load(Ordering::Acquire), ITERS);
    sched.detach();
}
