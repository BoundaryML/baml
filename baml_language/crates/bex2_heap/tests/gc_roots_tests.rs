//! Integration and concurrency tests for Layer 1 (`bex2_heap::GcRootTable`).

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use bex2_heap::{
    GcHandle, GcWeakHandle, Heap, LARGE_OBJECT_THRESHOLD, Mutator, SafepointCoordinator,
    read_string_str,
};
use bex2_heap_types::{ArrayStorageObject, CellObject, Object, ThinPtr, TruncatedTypeTag, Value};

const TEST_OBJ_TAG: TruncatedTypeTag = TruncatedTypeTag::from_raw(100);

fn val_obj<T: ?Sized>(ptr: ThinPtr<T>) -> Value {
    unsafe { Value::object(TEST_OBJ_TAG, ptr.cast::<Object>()) }
}

fn cell_int(val: Value) -> Option<i64> {
    let ptr = val.as_ptr()?;
    unsafe {
        ptr.cast::<CellObject>()
            .as_ref()
            .value
            .get_relaxed()
            .as_int()
    }
}

#[test]
fn strong_root_dedup_and_slot_reuse() {
    let mut mutator = Mutator::standalone(32 * 1024);
    let table = Arc::clone(mutator.heap().roots());

    let c1 = mutator.alloc_cell(Value::int(11));
    let c2 = mutator.alloc_cell(Value::int(22));
    let v1 = val_obj(c1);
    let v2 = val_obj(c2);

    let h1a = mutator.root(v1);
    let h1b = table.root(&mut mutator, v1);
    let h2 = mutator.root(v2);

    assert_eq!(h1a.root_id(), h1b.root_id());
    assert!(h1a.ptr_eq(&h1b));
    assert_eq!(h1a.strong_count(), 2);
    assert_ne!(h1a.root_id(), h2.root_id());
    assert_eq!(table.strong_count(), 2);

    assert_eq!(cell_int(mutator.resolve_root(&h1a)), Some(11));
    assert_eq!(cell_int(table.resolve(&mutator, &h2)), Some(22));

    // Dropping one clone does not free the slot.
    drop(h1a);
    assert_eq!(table.strong_count(), 2);
    assert_eq!(h1b.strong_count(), 1);
    assert_eq!(cell_int(mutator.resolve_root(&h1b)), Some(11));

    // Dropping the last clone frees the slot and makes it reusable.
    let freed_id = h1b.root_id();
    drop(h1b);
    assert_eq!(table.strong_count(), 1);

    let c3 = mutator.alloc_cell(Value::int(33));
    let h3 = mutator.root(val_obj(c3));
    assert_eq!(h3.root_id(), freed_id);
    assert_eq!(table.strong_count(), 2);
    assert_eq!(cell_int(mutator.resolve_root(&h3)), Some(33));

    drop(h2);
    drop(h3);
    assert_eq!(table.strong_count(), 0);
}

#[test]
fn minor_gc_relocates_strong_handle_and_rebuilds_by_addr() {
    let mut mutator = Mutator::standalone(32 * 1024);
    mutator.heap().set_stress_gc(false);
    let table = Arc::clone(mutator.heap().roots());

    let s = mutator.alloc_string("gc-root-minor-relocation-test-string-0123456789");
    let orig_addr = s.addr().as_ptr() as usize;
    let h = mutator.root(val_obj(s));
    let orig_id = h.root_id();

    // Minor GC copies the Nursery object to the other semi-space.
    mutator.collect_minor(0);

    let moved_val = mutator.resolve_root(&h);
    let moved_addr = moved_val.as_ptr().unwrap().addr().as_ptr() as usize;
    assert_ne!(
        moved_addr, orig_addr,
        "Minor GC should relocate Nursery object"
    );
    assert_eq!(
        unsafe { read_string_str(moved_val) },
        Some("gc-root-minor-relocation-test-string-0123456789")
    );

    // Rooting the relocated address must hit `by_addr` (after lazy rebuild) and return the same RootId.
    let h_again = mutator.root(moved_val);
    assert_eq!(h_again.root_id(), orig_id);
    assert!(h_again.ptr_eq(&h));
    assert_eq!(table.strong_count(), 1);

    // Promote across another Minor GC into Old-Gen and verify dedup still holds.
    mutator.collect_minor(0);
    let old_val = mutator.resolve_root(&h);
    let old_addr = old_val.as_ptr().unwrap().addr().as_ptr() as usize;
    assert!(
        mutator.heap().in_old(old_addr),
        "object should be promoted to Old-Gen after 2 minor GCs"
    );
    let h_old = mutator.root(old_val);
    assert_eq!(h_old.root_id(), orig_id);
    assert!(h_old.ptr_eq(&h));
    assert_eq!(
        unsafe { read_string_str(old_val) },
        Some("gc-root-minor-relocation-test-string-0123456789")
    );
}

#[test]
fn weak_root_lifecycle_nursery_old_gen_and_los() {
    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);
    let table = Arc::clone(mutator.heap().roots());

    // 1. Nursery weak root: survives while strong root exists, cleared on Minor GC after drop.
    let young_cell = mutator.alloc_cell(Value::int(101));
    let strong_young = mutator.root(val_obj(young_cell));
    let weak_young = mutator.downgrade_root(&strong_young);
    assert_eq!(table.strong_count(), 1);
    assert_eq!(table.weak_count(), 1);

    // Minor GC while strongly rooted: weak handle follows Nursery relocation and upgrades to same RootId.
    mutator.collect_minor(0);
    let upgraded_same = mutator
        .upgrade_root(&weak_young)
        .expect("live Nursery object must upgrade");
    assert_eq!(upgraded_same.root_id(), strong_young.root_id());
    assert!(upgraded_same.ptr_eq(&strong_young));
    assert_eq!(cell_int(mutator.resolve_root(&upgraded_same)), Some(101));
    drop(upgraded_same);

    // Drop strong root and trigger Minor GC -> Nursery object collected -> weak returns None.
    let dead_nursery = mutator.alloc_cell(Value::int(202));
    let strong_dead = mutator.root(val_obj(dead_nursery));
    let weak_dead = mutator.downgrade_root(&strong_dead);
    drop(strong_dead);
    mutator.collect_minor(0);
    assert!(
        mutator.upgrade_root(&weak_dead).is_none(),
        "dead Nursery object must clear weak root to None on Minor GC"
    );
    drop(weak_dead);

    // 2. Old-Gen weak root: promote `strong_young` to Old-Gen, test upgrade without strong root
    //    (kept alive via mutator stack root), then drop all strong roots and run Major GC.
    for _ in 0..3 {
        mutator.collect_minor(0);
    }
    let old_val = mutator.resolve_root(&strong_young);
    assert!(
        mutator
            .heap()
            .in_old(old_val.as_ptr().unwrap().addr().as_ptr() as usize)
    );
    let stack_idx = mutator.push_root(old_val);
    let old_root_id = strong_young.root_id();
    drop(strong_young);
    assert_eq!(table.strong_count(), 0);

    // Object is still kept alive by `mutator.root_values`, so Major GC keeps weak root live.
    mutator.collect_major(0);
    let re_rooted = mutator
        .upgrade_root(&weak_young)
        .expect("stack-rooted Old-Gen object must survive Major GC and upgrade");
    assert_eq!(cell_int(mutator.resolve_root(&re_rooted)), Some(101));
    // Slot was reused cleanly.
    assert_eq!(re_rooted.root_id(), old_root_id);

    // Now drop both the stack root and strong GcHandle -> Major GC clears weak root.
    mutator.pop_roots_to(stack_idx);
    drop(re_rooted);
    mutator.collect_major(0);
    assert!(
        mutator.upgrade_root(&weak_young).is_none(),
        "unrooted Old-Gen object must clear weak root on Major GC"
    );
    drop(weak_young);

    // 3. Large Object Space (LOS) weak root: survives while strongly rooted, cleared on Major GC after drop.
    const { assert!(1024 * 16 > LARGE_OBJECT_THRESHOLD) };
    let los_storage: ThinPtr<ArrayStorageObject> = mutator.alloc_array_storage(1024);
    assert!(
        mutator
            .heap()
            .in_large_object_space(los_storage.addr().as_ptr() as usize)
    );
    let strong_los = mutator.root(val_obj(los_storage));
    let weak_los = mutator.downgrade_root(&strong_los);

    mutator.collect_major(0);
    let up_los = mutator
        .upgrade_root(&weak_los)
        .expect("strongly rooted LOS object must survive Major GC");
    assert_eq!(up_los.root_id(), strong_los.root_id());
    drop(up_los);
    drop(strong_los);

    mutator.collect_major(0);
    assert!(
        mutator.upgrade_root(&weak_los).is_none(),
        "unrooted LOS object must clear weak root on Major GC"
    );
    drop(weak_los);

    assert_eq!(table.strong_count(), 0);
    assert_eq!(table.weak_count(), 0);
}

#[test]
fn major_gc_immix_defrag_updates_strong_and_weak_handles() {
    let mut mutator = Mutator::standalone(128 * 1024);
    mutator.heap().set_stress_gc(false);
    let table = Arc::clone(mutator.heap().roots());

    // Allocate 3200 CellObjects (~100 KiB -> ~4 Immix blocks of 32 KiB) and promote all to Old-Gen.
    let mut handles: Vec<(i64, GcHandle)> = Vec::with_capacity(3200);
    for i in 0..3200i64 {
        let c = mutator.alloc_cell(Value::int(i));
        handles.push((i, mutator.root(val_obj(c))));
    }
    let maj1 = mutator.collect_major(0);
    assert!(maj1.stats.old_committed_bytes >= 3 * 32 * 1024);

    // Keep 1 in every 64 cells (~1.5% occupancy -> sparse Swiss-cheese blocks < 25% threshold).
    // For half of the survivors, keep a strong GcHandle + a GcWeakHandle;
    // for the other half, keep a stack root + a GcWeakHandle (no strong GcHandle)
    // so defrag MUST fix up weak slots independently of strong slots.
    let mut strong_and_weak: Vec<(i64, GcHandle, GcWeakHandle)> = Vec::new();
    let mut stack_and_weak: Vec<(i64, usize, GcWeakHandle)> = Vec::new();
    for (i, h) in handles {
        if i % 64 == 0 {
            let w = mutator.downgrade_root(&h);
            if (i / 64) % 2 == 0 {
                strong_and_weak.push((i, h, w));
            } else {
                let v = mutator.resolve_root(&h);
                let idx = mutator.push_root(v);
                drop(h);
                stack_and_weak.push((i, idx, w));
            }
        } else {
            drop(h);
        }
    }

    let maj2 = mutator.collect_major(0);
    let maj3 = mutator.collect_major(0);
    let total_evacuated = maj2.stats.defrag_blocks_evacuated + maj3.stats.defrag_blocks_evacuated;
    assert!(
        total_evacuated >= 1,
        "expected Immix defrag to evacuate sparse blocks (maj2={}, maj3={})",
        maj2.stats.defrag_blocks_evacuated,
        maj3.stats.defrag_blocks_evacuated
    );

    // Every strong handle and its weak handle must point to the exact post-defrag object
    // and preserve 1:1 RootId dedup via `by_addr` rebuild!
    for (expected, h, w) in &strong_and_weak {
        let v = mutator.resolve_root(h);
        assert_eq!(cell_int(v), Some(*expected));

        let dedup = mutator.root(v);
        assert_eq!(dedup.root_id(), h.root_id());
        assert!(dedup.ptr_eq(h));

        let upgraded = mutator
            .upgrade_root(w)
            .expect("weak handle to defrag survivor must stay live");
        assert_eq!(upgraded.root_id(), h.root_id());
        assert!(upgraded.ptr_eq(h));
        assert_eq!(cell_int(mutator.resolve_root(&upgraded)), Some(*expected));
    }

    // Every stack-rooted survivor's weak handle must ALSO have been rewritten by DefragFixup!
    for (expected, stack_idx, w) in &stack_and_weak {
        let expected_val = mutator.get_root(*stack_idx);
        let upgraded = mutator
            .upgrade_root(w)
            .expect("weak handle to stack-rooted defrag survivor must stay live");
        let upgraded_val = mutator.resolve_root(&upgraded);
        assert_eq!(cell_int(upgraded_val), Some(*expected));
        assert_eq!(
            upgraded_val.as_ptr().unwrap().addr(),
            expected_val.as_ptr().unwrap().addr(),
            "weak handle must point to the exact post-defrag relocated object"
        );
    }

    drop(strong_and_weak);
    drop(stack_and_weak);
    mutator.pop_roots_to(0);
    assert_eq!(table.strong_count(), 0);
    assert_eq!(table.weak_count(), 0);
}

#[test]
fn dropping_handles_after_heap_shutdown_is_safe_and_non_leaking() {
    let (strong, weak, weak_table) = {
        let mut mutator = Mutator::standalone(16 * 1024);
        let c = mutator.alloc_cell(Value::int(777));
        let h = mutator.root(val_obj(c));
        let w = mutator.downgrade_root(&h);
        let weak_table = Arc::downgrade(mutator.heap().roots());
        assert!(weak_table.upgrade().is_some());
        (h, w, weak_table)
    };

    // Unreleased GcHandle / GcWeakHandle must NOT keep Heap / GcRootTable alive.
    assert!(
        weak_table.upgrade().is_none(),
        "GcRootTable must drop when Heap drops even while GcHandles still exist"
    );

    // Late drops after Heap shutdown must be safe no-ops (no panic, no UAF).
    drop(strong);
    drop(weak);
}

#[test]
fn concurrent_host_drops_and_root_races_during_stw_gc_never_deadlock() {
    let heap = Arc::new(Heap::with_initial_size(64 * 1024));
    heap.set_stress_gc(false);
    let safepoint = Arc::new(SafepointCoordinator::new());

    let done = Arc::new(AtomicBool::new(false));
    let drop_queue: Arc<Mutex<Vec<(GcHandle, GcWeakHandle)>>> = Arc::new(Mutex::new(Vec::new()));
    let barrier = Arc::new(Barrier::new(4));

    // Spawn 2 non-mutator host threads that continuously drop GcHandle & GcWeakHandle
    // concurrently while STW Minor and Major GCs are running!
    let mut host_threads = Vec::new();
    for _ in 0..2 {
        let done_c = Arc::clone(&done);
        let queue_c = Arc::clone(&drop_queue);
        let bar_c = Arc::clone(&barrier);
        host_threads.push(thread::spawn(move || {
            bar_c.wait();
            while !done_c.load(Ordering::Acquire) {
                let batch = {
                    let mut q = queue_c.lock().unwrap();
                    let take = q.len().min(32);
                    q.drain(..take).collect::<Vec<_>>()
                };
                if batch.is_empty() {
                    thread::yield_now();
                } else {
                    // Drop handles outside any lock while STW GC may be paused!
                    drop(batch);
                }
            }
            // Drain remaining items at end.
            let rem = std::mem::take(&mut *queue_c.lock().unwrap());
            drop(rem);
        }));
    }

    // Spawn 2 Mutator worker threads that allocate, root, deduplicate, downgrade,
    // upgrade, enqueue handles for host threads to drop, and hammer Minor & Major GCs.
    let mut worker_threads = Vec::new();
    for worker_id in 0..2i64 {
        let heap_c = Arc::clone(&heap);
        let sp_c = Arc::clone(&safepoint);
        let queue_c = Arc::clone(&drop_queue);
        let bar_c = Arc::clone(&barrier);
        worker_threads.push(thread::spawn(move || {
            let mut mutator = Mutator::new(heap_c, sp_c);
            bar_c.wait();

            let mut pinned_handles: Vec<(i64, GcHandle, GcWeakHandle)> = Vec::new();
            for iter in 0..400i64 {
                let expected = worker_id * 100_000 + iter;
                let cell = mutator.alloc_cell(Value::int(expected));
                let val = val_obj(cell);
                let h1 = mutator.root(val);
                let h2 = mutator.root(val);
                assert_eq!(h1.root_id(), h2.root_id());
                let w = mutator.downgrade_root(&h1);

                // Hand `h2` + a clone of `w` to the host drop queue while keeping `h1`
                // alive (or releasing both to exercise concurrent Drop + root races).
                if iter % 4 == 0 {
                    pinned_handles.push((expected, h1, w.clone()));
                    let mut q = queue_c.lock().unwrap();
                    q.push((h2, w));
                } else {
                    drop(h2);
                    // Re-root the same value right as host drops might race.
                    let v_again = mutator.resolve_root(&h1);
                    let h3 = mutator.root(v_again);
                    assert_eq!(h3.root_id(), h1.root_id());
                    drop(h3);
                    let mut q = queue_c.lock().unwrap();
                    q.push((h1, w));
                }

                if iter % 17 == 0 {
                    mutator.collect_minor(0);
                }
                if iter % 71 == 0 {
                    mutator.collect_major(0);
                }
                mutator.poll_safepoint();

                // Verify all locally pinned handles still resolve and upgrade accurately.
                if iter % 25 == 0 {
                    for (exp, h, w) in &pinned_handles {
                        let v = mutator.resolve_root(h);
                        assert_eq!(cell_int(v), Some(*exp));
                        let up = mutator
                            .upgrade_root(w)
                            .expect("pinned handle's weak must remain live");
                        assert_eq!(up.root_id(), h.root_id());
                    }
                }
            }

            // Final verification before dropping pinned handles.
            mutator.collect_major(0);
            for (exp, h, w) in &pinned_handles {
                let v = mutator.resolve_root(h);
                assert_eq!(cell_int(v), Some(*exp));
                let up = mutator
                    .upgrade_root(w)
                    .expect("pinned handle's weak must remain live after final Major GC");
                assert_eq!(up.root_id(), h.root_id());
            }
            drop(pinned_handles);
        }));
    }

    for wt in worker_threads {
        wt.join().unwrap();
    }
    done.store(true, Ordering::Release);
    for ht in host_threads {
        ht.join().unwrap();
    }

    assert_eq!(heap.roots().strong_count(), 0);
    assert_eq!(heap.roots().weak_count(), 0);
}
