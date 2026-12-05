//! Stop-The-World Cheney two-space copying collector supporting multi-`OSWorker`
//! root collection, extensible `ExtraRootVisitor` hooks (for Phase 2 suspended
//! `BexTask` frames), `StringSliceObject` settling, and post-resume finalizers
//! (`OwnedObject`, `BytesObject` / `ExternalStringObject` `Arc<[u8]>`, and
//! `InstanceObject` cleanup hooks).

use std::{ffi::c_void, ptr, sync::atomic::Ordering};

#[cfg(feature = "checks")]
use bex2_heap_types::value::TYPE_ID_MASK;
use bex2_heap_types::{
    layout::{
        ARRAY_SIZE, BOUND_METHOD_SIZE, BYTES_SIZE, CELL_SIZE, CLASS_SIZE, ENUM_SIZE,
        ENUM_VARIANT_SIZE, EXTERNAL_STRING_SIZE, FUTURE_OBSERVED_BIT, FUTURE_SIZE,
        HOST_CLOSURE_SIZE, INTERFACE_SIZE, MAP_SIZE, OWNED_SIZE, PACKAGE_SIZE, RAW_FUNCTION_SIZE,
        ROOT_IS_VALUE, STACK_MAP_VALUE, STRING_SLICE_SIZE, TYPE_SIZE,
    },
    object::{
        AnchorSegment, ArrayObject, ArrayStorageObject, BigintObject, BoundMethodObject,
        BytesObject, CellObject, ClassObject, CleanupFn, ClosureObject, EnumVariantObject,
        ExternalStringObject, FutureObject, InstanceObject, MapEntriesObject, MapIndexObject,
        MapObject, OwnedObject, PlainObject, RealizedFunctionObject, RustInstanceObject,
        StringObject, StringSliceObject, TupleObject, TypeObject, checked_align_up_16,
    },
    value::{HEADER_PAYLOAD_MASK, ObjectHeader, VALUE_ALIGN, Value, ValueHeader, WORD_SIZE, tag},
};

use crate::{
    heap::{Heap, SPACE_PER_LIVE, SendPtr, drop_arc_bytes_backing},
    space::{Space, next_space_size_for},
    stack_maps::StackMaps,
};

/// Visitor passed to an optional [`ExtraRootVisitorFn`] callback so external
/// subsystems (such as Phase 2's `bex2_scheduler` walking suspended `BexTask`
/// frames) participate in both Cheney copying and `StringSliceObject` settling.
pub trait RootVisitor {
    /// Visits an untagged heap-pointer word (`*mut usize`).
    ///
    /// # Safety
    /// `slot` must point to a valid, aligned word holding either `0` or a heap pointer.
    unsafe fn visit_word(&mut self, slot: *mut usize);

    /// Visits a 16-byte [`Value`] slot (`in_frame = true` permits `Value::OMITTED`).
    ///
    /// # Safety
    /// `slot` must point to a valid, 16-byte-aligned [`Value`].
    unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool);
}

/// Optional callback invoked during Stop-The-World GC to trace additional roots
/// outside registered `OSWorker`s (e.g., suspended `BexTask` stacks).
pub type ExtraRootVisitorFn = unsafe fn(context: *const c_void, visitor: &mut dyn RootVisitor);

/// Per-`OSWorker` root slice collected while all workers are stopped.
pub struct WorkerRootSet {
    pub anchor_head: *const AnchorSegment,
    pub root_values_ptr: *mut Value,
    pub root_values_len: usize,
    pub external_roots_ptr: *const usize,
    pub external_roots_len: usize,
    pub thrown_value: *mut Value,
    pub thrown_context: *mut Value,
}

/// Complete Stop-The-World root set across the shared `Runtime` and all `OSWorker`s.
pub struct StopTheWorldRoots<'a> {
    pub stack_maps: &'a StackMaps,
    pub globals_ptr: *mut Value,
    pub globals_len: usize,
    pub workers: &'a [WorkerRootSet],
    pub extra_visitor: Option<(ExtraRootVisitorFn, *const c_void)>,
}

/// Deferred finalizers returned by [`collect_stop_the_world`] to be executed
/// **after** resuming the world.
pub struct PendingFinalizers {
    /// Unreachable `OwnedObject` destructors `(drop_fn, data)`.
    pub owned_drops: Vec<(unsafe extern "C" fn(*mut c_void), *mut c_void)>,
    /// Unreachable `BytesObject` / `ExternalStringObject` `Arc<[u8]>` handles.
    pub external_arc_drops: Vec<*const c_void>,
    /// Unreachable `InstanceObject` cleanup hooks `(cleanup_fn, to_space_instance_value)`.
    ///
    /// Each instance and its transitive object graph have already been copied into
    /// to-space before sweeping native resources, and removed from `cleanup_instances`
    /// so every instance finalizes at most once.
    pub instance_cleanups: Vec<(CleanupFn, Value)>,
}

impl PendingFinalizers {
    /// Returns the total number of unreachable external resources queued for drop.
    pub fn external_drop_count(&self) -> usize {
        self.owned_drops.len() + self.external_arc_drops.len() + self.instance_cleanups.len()
    }

    /// Executes all non-BAML drops (`OwnedObject` destructors and `Arc<[u8]>` drops).
    pub fn run_native_drops(&mut self) {
        for (drop_fn, data) in self.owned_drops.drain(..) {
            unsafe { drop_fn(data) };
        }
        for backing in self.external_arc_drops.drain(..) {
            unsafe { drop_arc_bytes_backing(backing) };
        }
    }
}

/// Runs a full Stop-The-World Cheney collection across all workers, ensuring at
/// least `needed` bytes remain free in the new active semi-space.
///
/// Releases physical pages of `heap.spare` immediately after every flip.
///
/// # Safety
/// Must ONLY be called while all `OSWorker`s are stopped at safepoints or pinned
/// with `SAFEPOINT_STW_HOLD`.
pub unsafe fn collect_stop_the_world(
    heap: &Heap,
    roots: &StopTheWorldRoots<'_>,
    needed: usize,
) -> (PendingFinalizers, usize) {
    let mut pending = PendingFinalizers {
        owned_drops: Vec::new(),
        external_arc_drops: Vec::new(),
        instance_cleanups: Vec::new(),
    };

    let spaces = unsafe { &mut *heap.spaces.get() };
    let used = heap
        .bump
        .load(Ordering::Acquire)
        .saturating_sub(spaces.space.start as usize);

    let mut live = unsafe { copy_into(heap, spaces, roots, used, &mut pending) };

    // Compute next semi-space size (power-of-two 4x below 16 MiB live; 2x + 1 MiB
    // steps for larger live sets to cap RAM multiplier without sacrificing hot
    // nursery flip frequency; shrinks back toward `initial_space_size` when live drops).
    let live_plus_needed = live.saturating_add(needed);
    let multiplier = if live_plus_needed >= crate::space::LINEAR_GROWTH_THRESHOLD / 2 {
        2
    } else {
        SPACE_PER_LIVE
    };
    let target = live_plus_needed.saturating_mul(multiplier);
    let rounded_target = next_space_size_for(target).max(spaces.initial_space_size);
    if rounded_target > spaces.space.size || rounded_target <= spaces.space.size / 2 {
        spaces.next_space_size = rounded_target;
    } else {
        spaces.next_space_size = spaces.space.size;
    }

    if live.saturating_add(needed) > spaces.space.size {
        live = unsafe {
            copy_into(
                heap,
                spaces,
                roots,
                live.saturating_add(needed),
                &mut pending,
            )
        };
    }

    (pending, live)
}

unsafe fn copy_into(
    heap: &Heap,
    spaces: &mut crate::heap::HeapSpaces,
    roots: &StopTheWorldRoots<'_>,
    min_size: usize,
    pending: &mut PendingFinalizers,
) -> usize {
    let required = checked_align_up_16(spaces.next_space_size.max(min_size).max(VALUE_ALIGN))
        .expect("to-space size overflow");

    // Reuse `spare` when it fits without being wildly oversized (allowing shrinkage).
    let to_space = match spaces.spare.take() {
        Some(spare) if spare.size >= required && spare.size <= required.saturating_mul(2) => spare,
        _ => Space::new(required),
    };

    let from_start = spaces.space.start as usize;
    let from_end = from_start + spaces.space.size;
    let to_start = to_space.start as usize;
    let to_end = to_start + to_space.size;

    let mut copier = Copier {
        from_start,
        from_end,
        to_start,
        to_end,
        to_alloc: to_start,
        seen_slices: Vec::new(),
    };

    // 1. Walk shared program globals via raw pointer.
    if !roots.globals_ptr.is_null() {
        for i in 0..roots.globals_len {
            unsafe { copier.forward_value(roots.globals_ptr.add(i), false) };
        }
    }

    // 2. Walk every registered OSWorker's stack anchors, root_values, external_roots, exceptions.
    for worker in roots.workers {
        unsafe { copier.walk_stack(roots.stack_maps, worker.anchor_head) };

        if !worker.root_values_ptr.is_null() {
            for i in 0..worker.root_values_len {
                unsafe { copier.forward_value(worker.root_values_ptr.add(i), false) };
            }
        }

        if !worker.external_roots_ptr.is_null() {
            for i in 0..worker.external_roots_len {
                let entry = unsafe { *worker.external_roots_ptr.add(i) };
                if entry & ROOT_IS_VALUE == 0 {
                    unsafe { copier.forward_word(entry as *mut usize) };
                } else {
                    unsafe { copier.forward_value((entry & !ROOT_IS_VALUE) as *mut Value, false) };
                }
            }
        }

        if !worker.thrown_value.is_null() {
            unsafe { copier.forward_value(worker.thrown_value, false) };
        }
        if !worker.thrown_context.is_null() {
            unsafe { copier.forward_value(worker.thrown_context, false) };
        }
    }

    // 3. Walk optional external roots (e.g., Phase 2 suspended BexTask stacks).
    if let Some((visitor_fn, ctx)) = roots.extra_visitor {
        struct ForwardAdapter<'a>(&'a mut Copier);
        impl RootVisitor for ForwardAdapter<'_> {
            unsafe fn visit_word(&mut self, slot: *mut usize) {
                unsafe { self.0.forward_word(slot) };
            }
            unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool) {
                unsafe { self.0.forward_value(slot, in_frame) };
            }
        }
        let mut adapter = ForwardAdapter(&mut copier);
        unsafe { visitor_fn(ctx, &mut adapter) };
    }

    // 3b. Forward any cleanup instances already revived in an earlier pass of
    // `collect_stop_the_world` (when a second copy is needed to grow the semi-space).
    for (_, inst_val) in &mut pending.instance_cleanups {
        unsafe { copier.forward_value(inst_val, false) };
    }

    // 4. Cheney breadth-first scan loop over copied to-space objects.
    let mut scan_ptr = copier.to_start;
    while scan_ptr < copier.to_alloc {
        let obj_size = unsafe { copier.scan_object(scan_ptr) };
        debug_assert!(obj_size >= VALUE_ALIGN && obj_size % VALUE_ALIGN == 0);
        scan_ptr += obj_size;
    }

    // 4b. Revive unreachable cleanup-registered InstanceObjects into to-space and
    // Cheney-scan their transitive graphs BEFORE settling slices and BEFORE sweeping
    // OwnedObjects / external Arc<[u8]> backings. Removing them from `cleanup_instances`
    // guarantees each instance finalizes at most once.
    {
        let mut cleanup_guard = heap.cleanup_instances.lock().unwrap();
        let mut surviving_cleanup = Vec::new();
        let mut dead_cleanups: Vec<(CleanupFn, usize)> = Vec::new();
        for SendPtr(old_ptr) in cleanup_guard.drain(..) {
            if old_ptr.is_null() {
                continue;
            }
            let addr = old_ptr as usize;
            if addr >= from_start && addr < from_end {
                let hdr = unsafe { (*old_ptr).header };
                if hdr.is_forwarded() {
                    surviving_cleanup.push(SendPtr(hdr.forwarding_addr() as *mut InstanceObject));
                } else {
                    unsafe {
                        let class = (*old_ptr).class;
                        if !class.is_null() {
                            let real_class = resolve_class_ptr(class, from_start, from_end);
                            if let Some(cleanup_fn) = (*real_class).cleanup_fn {
                                dead_cleanups.push((cleanup_fn, addr));
                            }
                        }
                    }
                }
            } else {
                surviving_cleanup.push(SendPtr(old_ptr));
            }
        }
        *cleanup_guard = surviving_cleanup;
        drop(cleanup_guard);

        for (cleanup_fn, addr) in dead_cleanups {
            let new_addr = unsafe { copier.copy_object(addr) };
            pending
                .instance_cleanups
                .push((cleanup_fn, Value::ptr(tag::INSTANCE, new_addr as *mut u8)));
        }

        while scan_ptr < copier.to_alloc {
            let obj_size = unsafe { copier.scan_object(scan_ptr) };
            debug_assert!(obj_size >= VALUE_ALIGN && obj_size % VALUE_ALIGN == 0);
            scan_ptr += obj_size;
        }
    }

    // 5. Settle StringSliceObjects (flatten orphan slices when strictly smaller than parent).
    let any_flattened = unsafe { copier.settle_slices() };
    if any_flattened {
        unsafe { copier.rewrite_flattened_slices(roots) };
    }

    // 6. Sweep OwnedObjects: defer drops of unreachable objects, update live pointers.
    {
        let mut owned_guard = heap.owned_objects.lock().unwrap();
        let mut surviving_owned = Vec::new();
        for SendPtr(old_ptr) in owned_guard.drain(..) {
            if old_ptr.is_null() {
                continue;
            }
            let addr = old_ptr as usize;
            if addr >= from_start && addr < from_end {
                let hdr = unsafe { (*old_ptr).header };
                if hdr.is_forwarded() {
                    surviving_owned.push(SendPtr(hdr.forwarding_addr() as *mut OwnedObject));
                } else if let Some(drop_fn) = unsafe { (*old_ptr).drop_fn } {
                    pending
                        .owned_drops
                        .push((drop_fn, unsafe { (*old_ptr).data }));
                }
            } else {
                surviving_owned.push(SendPtr(old_ptr));
            }
        }
        heap.owned_live_after_gc
            .store(surviving_owned.len(), Ordering::Relaxed);
        heap.owned_since_gc.store(0, Ordering::Relaxed);
        *owned_guard = surviving_owned;
    }

    // 6b. Sweep watched futures: update live ones; report dead ones, observed or not.
    {
        let mut guard = heap.watched_futures.lock().unwrap();
        let mut surviving = Vec::with_capacity(guard.len());
        for mut w in guard.drain(..) {
            let addr = w.future as usize;
            if addr < from_start || addr >= from_end {
                surviving.push(w);
                continue;
            }
            // SAFETY: a dead object stays readable in from-space until the
            // next collection; a live one holds its forwarding header.
            let hdr = unsafe { (*w.future).header };
            if hdr.is_forwarded() {
                w.future = hdr.forwarding_addr() as *mut FutureObject;
                surviving.push(w);
            } else {
                // SAFETY: as above.
                let state = unsafe { (*w.future).state.load(Ordering::Acquire) };
                let notify = if state & FUTURE_OBSERVED_BIT == 0 {
                    w.on_unobserved
                } else {
                    w.on_observed
                };
                pending.owned_drops.push((notify, w.data));
            }
        }
        *guard = surviving;
    }

    // 7. Sweep external BytesObjects and ExternalStringObjects: keep live Arc<[u8]>s,
    // defer dropping unreachable Arc<[u8]> handles until after world resumes.
    let mut live_ext_bytes = 0usize;
    {
        let mut bytes_guard = heap.external_bytes.lock().unwrap();
        let mut surviving_bytes = Vec::new();
        for SendPtr(old_ptr) in bytes_guard.drain(..) {
            if old_ptr.is_null() {
                continue;
            }
            let addr = old_ptr as usize;
            if addr >= from_start && addr < from_end {
                let hdr = unsafe { (*old_ptr).header };
                if hdr.is_forwarded() {
                    let new_ptr = hdr.forwarding_addr() as *mut BytesObject;
                    live_ext_bytes = live_ext_bytes.saturating_add(unsafe { (*new_ptr).len });
                    surviving_bytes.push(SendPtr(new_ptr));
                } else {
                    let backing = unsafe { (*old_ptr).backing };
                    if !backing.is_null() {
                        pending.external_arc_drops.push(backing);
                    }
                }
            } else {
                live_ext_bytes = live_ext_bytes.saturating_add(unsafe { (*old_ptr).len });
                surviving_bytes.push(SendPtr(old_ptr));
            }
        }
        *bytes_guard = surviving_bytes;
    }
    {
        let mut ext_str_guard = heap.external_strings.lock().unwrap();
        let mut surviving_strings = Vec::new();
        for SendPtr(old_ptr) in ext_str_guard.drain(..) {
            if old_ptr.is_null() {
                continue;
            }
            let addr = old_ptr as usize;
            if addr >= from_start && addr < from_end {
                let hdr = unsafe { (*old_ptr).header };
                if hdr.is_forwarded() {
                    let new_ptr = hdr.forwarding_addr() as *mut ExternalStringObject;
                    live_ext_bytes = live_ext_bytes.saturating_add(unsafe { (*new_ptr).byte_len });
                    surviving_strings.push(SendPtr(new_ptr));
                } else {
                    let backing = unsafe { (*old_ptr).backing };
                    if !backing.is_null() {
                        pending.external_arc_drops.push(backing);
                    }
                }
            } else {
                live_ext_bytes = live_ext_bytes.saturating_add(unsafe { (*old_ptr).byte_len });
                surviving_strings.push(SendPtr(old_ptr));
            }
        }
        *ext_str_guard = surviving_strings;
    }
    heap.external_bytes_live
        .store(live_ext_bytes, Ordering::Relaxed);
    heap.external_bytes_since_gc.store(0, Ordering::Relaxed);

    // 8. Swap active semi-space and release physical pages on large `old_space`s
    // (> 32 MiB) so big idle spare spaces hold 0 bytes of physical RAM between GCs
    // while hot <= 32 MiB spaces avoid per-flip kernel zero-page-fault overhead.
    // Cleanup instances were already revived into `to_space` in step 4b, so `old_space`
    // is never referenced again.
    let old_space = std::mem::replace(&mut spaces.space, to_space);
    if old_space.size > crate::space::LINEAR_GROWTH_THRESHOLD {
        old_space.release_physical_pages();
    }
    spaces.spare = Some(old_space);

    let live_bytes = copier.to_alloc.saturating_sub(to_start);
    unsafe {
        heap.publish_space_after_gc(
            spaces.space.start as usize,
            spaces.space.size,
            copier.to_alloc,
        );
    }
    live_bytes
}

/// Computes the exact 16-byte-aligned byte size of any heap object from its header.
///
/// Covers EVERY active heap tag in `tag::FIRST_HEAP_TAG..tag::TAGS_END`.
pub unsafe fn object_byte_size(
    addr: usize,
    hdr: ObjectHeader,
    from_start: usize,
    from_end: usize,
) -> usize {
    match hdr.type_id() {
        tag::INSTANCE => unsafe {
            let inst = addr as *const InstanceObject;
            let class = resolve_class_ptr((*inst).class, from_start, from_end);
            InstanceObject::alloc_size((*class).slot_count())
        },
        tag::STRING => unsafe {
            let s = addr as *const StringObject;
            StringObject::alloc_size((*s).byte_len)
        },
        tag::EXTERNAL_STRING => EXTERNAL_STRING_SIZE,
        tag::STRING_SLICE => STRING_SLICE_SIZE,
        tag::ARRAY => ARRAY_SIZE,
        tag::ARRAY_STORAGE => unsafe {
            let storage = addr as *const ArrayStorageObject;
            ArrayStorageObject::alloc_size((*storage).cap)
        },
        tag::MAP => MAP_SIZE,
        tag::MAP_ENTRIES => unsafe {
            let entries = addr as *const MapEntriesObject;
            MapEntriesObject::alloc_size((*entries).cap)
        },
        tag::MAP_INDEX => unsafe {
            let idx = addr as *const MapIndexObject;
            MapIndexObject::alloc_size((*idx).bucket_count)
        },
        tag::BYTES => BYTES_SIZE,
        tag::CELL => CELL_SIZE,
        tag::TUPLE => unsafe {
            let tup = addr as *const TupleObject;
            TupleObject::alloc_size((*tup).len)
        },
        tag::CLOSURE => unsafe {
            let clo = addr as *const ClosureObject;
            ClosureObject::alloc_size((*clo).capture_count)
        },
        tag::BOUND_METHOD => BOUND_METHOD_SIZE,
        tag::RAW_FUNCTION => RAW_FUNCTION_SIZE,
        tag::REALIZED_FUNCTION => unsafe {
            let rf = addr as *const RealizedFunctionObject;
            RealizedFunctionObject::alloc_size((*rf).type_arg_count)
        },
        tag::HOST_CLOSURE => HOST_CLOSURE_SIZE,
        tag::RUST_INSTANCE => unsafe {
            let ri = addr as *const RustInstanceObject;
            RustInstanceObject::alloc_size((*ri).generic_count)
        },
        tag::FUTURE => FUTURE_SIZE,
        tag::ENUM_VARIANT => ENUM_VARIANT_SIZE,
        tag::ENUM => ENUM_SIZE,
        tag::CLASS => CLASS_SIZE,
        tag::INTERFACE => INTERFACE_SIZE,
        tag::TYPE => TYPE_SIZE,
        tag::PACKAGE => PACKAGE_SIZE,
        tag::BIGINT => unsafe {
            let bi = addr as *const BigintObject;
            #[allow(clippy::cast_possible_truncation)]
            BigintObject::alloc_size((*bi).limb_count as usize)
        },
        tag::OWNED => OWNED_SIZE,
        tag::PLAIN => unsafe {
            let p = addr as *const PlainObject;
            #[allow(clippy::cast_possible_truncation)]
            PlainObject::alloc_size((*p).words as usize)
        },
        other => panic!("GC encountered unknown heap object tag {other} at {addr:#x}"),
    }
}

#[inline]
unsafe fn resolve_class_ptr(
    class: *const ClassObject,
    from_start: usize,
    from_end: usize,
) -> *const ClassObject {
    let addr = class as usize;
    if addr >= from_start && addr < from_end {
        let hdr = unsafe { (*class).header };
        if hdr.is_forwarded() {
            return hdr.forwarding_addr() as *const ClassObject;
        }
    }
    class
}

struct Copier {
    from_start: usize,
    from_end: usize,
    to_start: usize,
    to_end: usize,
    to_alloc: usize,
    seen_slices: Vec<*mut StringSliceObject>,
}

impl Copier {
    #[inline]
    fn in_from_space(&self, addr: usize) -> bool {
        addr >= self.from_start && addr < self.from_end
    }

    #[inline]
    fn in_to_space(&self, addr: usize) -> bool {
        addr >= self.to_start && addr < self.to_alloc
    }

    unsafe fn walk_stack(&mut self, maps: &StackMaps, anchor_head: *const AnchorSegment) {
        let mut seg = anchor_head;
        while !seg.is_null() {
            let (stop_fp, mut sp, mut pc, mut fp) = unsafe {
                (
                    (*seg).stop_fp,
                    (*seg).anchor_sp,
                    (*seg).anchor_pc,
                    (*seg).anchor_fp,
                )
            };
            if fp != 0 {
                while fp != 0 && fp != stop_fp {
                    if let Some(entries) = maps.slots(pc) {
                        for &entry in entries {
                            let entry = entry as usize;
                            if entry & STACK_MAP_VALUE == 0 {
                                unsafe { self.forward_word((sp + entry) as *mut usize) };
                            } else {
                                unsafe {
                                    self.forward_value(
                                        (sp + (entry & !STACK_MAP_VALUE)) as *mut Value,
                                        true,
                                    );
                                }
                            }
                        }
                    }
                    sp = fp + 2 * WORD_SIZE;
                    pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
                    fp = unsafe { *(fp as *const usize) };
                }
            }
            seg = unsafe { (*seg).prev.cast_const() };
        }
    }

    unsafe fn forward_word(&mut self, slot: *mut usize) {
        let addr = unsafe { *slot };
        if addr == 0 || !self.in_from_space(addr) {
            return;
        }
        let new_addr = unsafe { self.copy_object(addr) };
        unsafe { *slot = new_addr };
    }

    unsafe fn forward_value(&mut self, slot: *mut Value, in_frame: bool) {
        let val = unsafe { *slot };

        #[cfg(feature = "checks")]
        {
            if !val.is_heap_ptr() {
                assert_eq!(
                    val.header.0 & !TYPE_ID_MASK,
                    0,
                    "GC invariant violation: stray upper bits in immediate tag {:#x} at {slot:p}",
                    val.header.0
                );
                if !in_frame {
                    assert!(
                        !val.is_omitted(),
                        "GC invariant violation: OMITTED value outside stack frame at {slot:p}"
                    );
                }
            }
        }
        let _ = in_frame;

        if !val.is_heap_ptr() {
            return;
        }

        let addr = val.payload.0;
        #[cfg(feature = "checks")]
        assert!(
            addr != 0,
            "GC invariant violation: null payload for heap tag {} at {slot:p}",
            val.type_id()
        );
        #[cfg(not(feature = "checks"))]
        if addr == 0 {
            return;
        }

        #[cfg(feature = "checks")]
        {
            let target_hdr = unsafe { *(addr as *const ObjectHeader) };
            let real_hdr = if target_hdr.is_forwarded() {
                unsafe { *(target_hdr.forwarding_addr() as *const ObjectHeader) }
            } else {
                target_hdr
            };
            assert!(
                !real_hdr.is_locked(),
                "GC invariant violation: LOCK_BIT still set on object header {:#x} during Stop-The-World GC at {slot:p}",
                real_hdr.0
            );
            assert_eq!(
                val.header.0,
                tag::tag_of_header(real_hdr.0),
                "GC invariant violation: value tag {:#x} mismatches object header {:#x} at {slot:p}",
                val.header.0,
                real_hdr.0
            );
        }

        if !self.in_from_space(addr) {
            return;
        }

        let new_addr = unsafe { self.copy_object(addr) };
        unsafe {
            (*slot).payload.0 = new_addr;
        }
    }

    unsafe fn copy_object(&mut self, old_addr: usize) -> usize {
        let hdr_ptr = old_addr as *mut ObjectHeader;
        let hdr = unsafe { *hdr_ptr };
        if hdr.is_forwarded() {
            return hdr.forwarding_addr();
        }

        let size = unsafe { object_byte_size(old_addr, hdr, self.from_start, self.from_end) };
        debug_assert!(size >= VALUE_ALIGN && size % VALUE_ALIGN == 0);
        assert!(
            self.to_alloc + size <= self.to_end,
            "to-space overflow during Cheney copy (need {size}, avail {})",
            self.to_end.saturating_sub(self.to_alloc)
        );

        let new_addr = self.to_alloc;
        self.to_alloc += size;

        unsafe {
            ptr::copy_nonoverlapping(old_addr as *const u8, new_addr as *mut u8, size);
            *hdr_ptr = ObjectHeader::forwarded(new_addr);
        }
        new_addr
    }

    /// Scans one object already residing in to-space and returns its byte size.
    unsafe fn scan_object(&mut self, addr: usize) -> usize {
        let hdr = unsafe { *(addr as *const ObjectHeader) };
        let size = unsafe { object_byte_size(addr, hdr, self.from_start, self.from_end) };

        match hdr.type_id() {
            tag::INSTANCE => unsafe {
                let inst = addr as *mut InstanceObject;
                self.forward_word(ptr::addr_of_mut!((*inst).class).cast::<usize>());
                let class = (*inst).class;
                let slot_count = (*class).slot_count();
                let slots = InstanceObject::slots_ptr(inst);
                for i in 0..slot_count {
                    self.forward_value(slots.add(i), false);
                }
            },
            tag::STRING_SLICE => {
                // Defer forwarding parent until settle_slices so slices don't pin dead parents.
                self.seen_slices.push(addr as *mut StringSliceObject);
            }
            tag::ARRAY => unsafe {
                let arr = addr as *mut ArrayObject;
                self.forward_word(ptr::addr_of_mut!((*arr).elem_ty).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*arr).storage).cast::<usize>());
                // Clear dead tail slots `storage.data[arr.len..storage.cap]` to `Value::NULL`
                // during Stop-The-World GC (zero concurrent wait-free readers). Because
                // `array_pop` intentionally leaves the popped slot untouched for concurrent
                // `array_get` snapshots, clearing dead tails here before `ARRAY_STORAGE` is
                // scanned guarantees popped elements are never kept alive past this cycle.
                let storage = (*arr).storage;
                if !storage.is_null() {
                    let len = (*arr).len;
                    let cap = (*storage).cap;
                    if len < cap {
                        let data = ArrayStorageObject::data_ptr(storage);
                        for i in len..cap {
                            *data.add(i) = Value::NULL;
                        }
                    }
                }
            },
            tag::ARRAY_STORAGE => unsafe {
                let storage = addr as *mut ArrayStorageObject;
                let cap = (*storage).cap;
                let data = ArrayStorageObject::data_ptr(storage);
                for i in 0..cap {
                    self.forward_value(data.add(i), false);
                }
            },
            tag::MAP => unsafe {
                let map = addr as *mut MapObject;
                self.forward_word(ptr::addr_of_mut!((*map).key_ty).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*map).val_ty).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*map).entries).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*map).index).cast::<usize>());
            },
            tag::MAP_ENTRIES => unsafe {
                let entries_obj = addr as *mut MapEntriesObject;
                let cap = (*entries_obj).cap;
                let entries = MapEntriesObject::entries_ptr(entries_obj);
                for i in 0..cap {
                    let entry = entries.add(i);
                    self.forward_value(ptr::addr_of_mut!((*entry).key), false);
                    self.forward_value(ptr::addr_of_mut!((*entry).val), false);
                }
            },
            tag::CELL => unsafe {
                let cell = addr as *mut CellObject;
                self.forward_value(ptr::addr_of_mut!((*cell).value), false);
            },
            tag::TUPLE => unsafe {
                let tup = addr as *mut TupleObject;
                let len = (*tup).len;
                let slots = TupleObject::slots_ptr(tup);
                for i in 0..len {
                    self.forward_value(slots.add(i), false);
                }
            },
            tag::CLOSURE => unsafe {
                let clo = addr as *mut ClosureObject;
                let count = (*clo).capture_count;
                let captures = ClosureObject::captures_ptr(clo);
                for i in 0..count {
                    self.forward_value(captures.add(i), false);
                }
            },
            tag::BOUND_METHOD => unsafe {
                let bm = addr as *mut BoundMethodObject;
                self.forward_value(ptr::addr_of_mut!((*bm).receiver), false);
            },
            tag::REALIZED_FUNCTION => unsafe {
                let rf = addr as *mut RealizedFunctionObject;
                self.forward_word(ptr::addr_of_mut!((*rf).raw_fn).cast::<usize>());
                let count = (*rf).type_arg_count;
                let args = RealizedFunctionObject::type_args_ptr(rf);
                for i in 0..count {
                    self.forward_word(args.add(i).cast::<usize>());
                }
            },
            tag::RUST_INSTANCE => unsafe {
                let ri = addr as *mut RustInstanceObject;
                self.forward_word(ptr::addr_of_mut!((*ri).class).cast::<usize>());
                let count = (*ri).generic_count;
                let generics = RustInstanceObject::generics_ptr(ri);
                for i in 0..count {
                    self.forward_word(generics.add(i).cast::<usize>());
                }
            },
            tag::FUTURE => unsafe {
                let future = addr as *mut FutureObject;
                self.forward_value(ptr::addr_of_mut!((*future).value), false);
                self.forward_value(ptr::addr_of_mut!((*future).context), false);
            },
            tag::ENUM_VARIANT => unsafe {
                let ev = addr as *mut EnumVariantObject;
                self.forward_word(ptr::addr_of_mut!((*ev).enum_class).cast::<usize>());
            },
            tag::TYPE => unsafe {
                let ty = addr as *mut TypeObject;
                self.forward_word(ptr::addr_of_mut!((*ty).class).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*ty).interface).cast::<usize>());
            },
            // Pointer-free inside the Cheney semi-space (BytesObject & ExternalStringObject
            // point to non-moving off-heap Arc<[u8]> memory swept after copying).
            tag::STRING
            | tag::EXTERNAL_STRING
            | tag::BYTES
            | tag::MAP_INDEX
            | tag::BIGINT
            | tag::OWNED
            | tag::PLAIN
            | tag::RAW_FUNCTION
            | tag::HOST_CLOSURE
            | tag::CLASS
            | tag::ENUM
            | tag::INTERFACE
            | tag::PACKAGE => {}
            other => panic!("GC scan encountered unknown tag {other} at {addr:#x}"),
        }

        size
    }

    /// Settles all live `StringSliceObject`s encountered during this cycle.
    unsafe fn settle_slices(&mut self) -> bool {
        if self.seen_slices.is_empty() {
            return false;
        }

        // Pass 1: accumulate exact 16-byte allocation units per unreached parent.
        for &slice_ptr in &self.seen_slices {
            let parent = unsafe { (*slice_ptr).parent };
            let parent_addr = parent as usize;
            if parent.is_null() || !self.in_from_space(parent_addr) {
                continue;
            }
            let hdr = unsafe { (*parent).header };
            if hdr.is_forwarded() {
                unsafe {
                    (*slice_ptr).parent = hdr.forwarding_addr() as *mut StringObject;
                }
                continue;
            }

            let cur_units = if hdr.is_slice_marked() {
                hdr.payload_27() as usize
            } else {
                0
            };
            let slice_len = unsafe { (*slice_ptr).byte_len };
            let slice_units = StringObject::alloc_size(slice_len) >> 4;
            let sum_units = cur_units
                .saturating_add(slice_units)
                .min(HEADER_PAYLOAD_MASK);
            #[allow(clippy::cast_possible_truncation)]
            let marked =
                ObjectHeader::with_payload(tag::STRING, sum_units as u32).with_slice_mark();
            unsafe { (*parent).header = marked };
        }

        // Pass 2: uniform per-parent flatten vs copy-parent decision.
        let mut any_flattened = false;
        let slices = std::mem::take(&mut self.seen_slices);

        for slice_ptr in slices {
            let parent = unsafe { (*slice_ptr).parent };
            let parent_addr = parent as usize;
            if parent.is_null() || !self.in_from_space(parent_addr) {
                continue;
            }

            let hdr = unsafe { (*parent).header };
            if hdr.is_forwarded() {
                unsafe {
                    (*slice_ptr).parent = hdr.forwarding_addr() as *mut StringObject;
                }
                continue;
            }

            let parent_len = unsafe { (*parent).byte_len };
            let parent_units = StringObject::alloc_size(parent_len) >> 4;
            let combined_units = if hdr.is_slice_marked() {
                hdr.payload_27() as usize
            } else {
                HEADER_PAYLOAD_MASK
            };

            if combined_units < HEADER_PAYLOAD_MASK && combined_units < parent_units {
                let slice_len = unsafe { (*slice_ptr).byte_len };
                let flat_size = StringObject::alloc_size(slice_len);
                assert!(
                    self.to_alloc + flat_size <= self.to_end,
                    "to-space overflow flattening StringSliceObject (need {flat_size}, avail {})",
                    self.to_end.saturating_sub(self.to_alloc)
                );

                let new_str_addr = self.to_alloc;
                self.to_alloc += flat_size;
                let new_str = new_str_addr as *mut StringObject;
                unsafe {
                    ptr::write_bytes(new_str_addr as *mut u8, 0, flat_size);
                    (*new_str).header = ObjectHeader::new(tag::STRING);
                    (*new_str).byte_len = slice_len;
                    let src = StringObject::data_ptr(parent).add((*slice_ptr).byte_offset);
                    let dst = StringObject::data_ptr_mut(new_str);
                    ptr::copy_nonoverlapping(src, dst, slice_len);

                    (*slice_ptr).header = ObjectHeader::forwarded(new_str_addr);
                }
                any_flattened = true;
            } else {
                unsafe { (*parent).header = ObjectHeader::new(tag::STRING) };
                let new_parent = unsafe { self.copy_object(parent_addr) };
                unsafe { (*slice_ptr).parent = new_parent as *mut StringObject };
            }
        }

        any_flattened
    }

    /// Rewrites all pointers and `Value` tags pointing to flattened `StringSliceObject`s
    /// so they point directly at the newly allocated `StringObject` with tag `STRING`.
    unsafe fn rewrite_flattened_slices(&self, roots: &StopTheWorldRoots<'_>) {
        // 1. Rewrite shared globals.
        if !roots.globals_ptr.is_null() {
            for i in 0..roots.globals_len {
                unsafe { self.rewrite_value_slice(roots.globals_ptr.add(i)) };
            }
        }

        // 2. Rewrite all OSWorker roots.
        for worker in roots.workers {
            unsafe { self.rewrite_stack_slices(roots.stack_maps, worker.anchor_head) };
            if !worker.root_values_ptr.is_null() {
                for i in 0..worker.root_values_len {
                    unsafe { self.rewrite_value_slice(worker.root_values_ptr.add(i)) };
                }
            }
            if !worker.external_roots_ptr.is_null() {
                for i in 0..worker.external_roots_len {
                    let entry = unsafe { *worker.external_roots_ptr.add(i) };
                    if entry & ROOT_IS_VALUE == 0 {
                        unsafe { self.rewrite_word_slice(entry as *mut usize) };
                    } else {
                        unsafe {
                            self.rewrite_value_slice((entry & !ROOT_IS_VALUE) as *mut Value);
                        }
                    }
                }
            }
            if !worker.thrown_value.is_null() {
                unsafe { self.rewrite_value_slice(worker.thrown_value) };
            }
            if !worker.thrown_context.is_null() {
                unsafe { self.rewrite_value_slice(worker.thrown_context) };
            }
        }

        // 3. Rewrite optional external roots.
        if let Some((visitor_fn, ctx)) = roots.extra_visitor {
            struct RewriteAdapter<'a>(&'a Copier);
            impl RootVisitor for RewriteAdapter<'_> {
                unsafe fn visit_word(&mut self, slot: *mut usize) {
                    unsafe { self.0.rewrite_word_slice(slot) };
                }
                unsafe fn visit_value(&mut self, slot: *mut Value, _in_frame: bool) {
                    unsafe { self.0.rewrite_value_slice(slot) };
                }
            }
            let mut adapter = RewriteAdapter(self);
            unsafe { visitor_fn(ctx, &mut adapter) };
        }

        // 4. Rewrite every object slot in to-space, skipping flattened slice shells.
        let mut scan = self.to_start;
        while scan < self.to_alloc {
            let hdr = unsafe { *(scan as *const ObjectHeader) };
            if hdr.is_forwarded() {
                scan += STRING_SLICE_SIZE;
                continue;
            }
            let size = unsafe { object_byte_size(scan, hdr, self.from_start, self.from_end) };
            unsafe { self.rewrite_object_slices(scan, hdr) };
            scan += size;
        }

        // 5. Neutralize flattened StringSliceObject shells into valid dead PlainObjects.
        let mut clean = self.to_start;
        while clean < self.to_alloc {
            let hdr_ptr = clean as *mut ObjectHeader;
            let hdr = unsafe { *hdr_ptr };
            if hdr.is_forwarded() {
                let plain = clean as *mut PlainObject;
                unsafe {
                    (*plain).header = ObjectHeader::new(tag::PLAIN);
                    (*plain).words = 2; // 16 + 2*8 = 32 bytes == STRING_SLICE_SIZE
                }
                clean += STRING_SLICE_SIZE;
            } else {
                let size = unsafe { object_byte_size(clean, hdr, self.from_start, self.from_end) };
                clean += size;
            }
        }
    }

    unsafe fn rewrite_stack_slices(&self, maps: &StackMaps, anchor_head: *const AnchorSegment) {
        let mut seg = anchor_head;
        while !seg.is_null() {
            let (stop_fp, mut sp, mut pc, mut fp) = unsafe {
                (
                    (*seg).stop_fp,
                    (*seg).anchor_sp,
                    (*seg).anchor_pc,
                    (*seg).anchor_fp,
                )
            };
            if fp != 0 {
                while fp != 0 && fp != stop_fp {
                    if let Some(entries) = maps.slots(pc) {
                        for &entry in entries {
                            let entry = entry as usize;
                            if entry & STACK_MAP_VALUE == 0 {
                                unsafe { self.rewrite_word_slice((sp + entry) as *mut usize) };
                            } else {
                                unsafe {
                                    self.rewrite_value_slice(
                                        (sp + (entry & !STACK_MAP_VALUE)) as *mut Value,
                                    );
                                }
                            }
                        }
                    }
                    sp = fp + 2 * WORD_SIZE;
                    pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
                    fp = unsafe { *(fp as *const usize) };
                }
            }
            seg = unsafe { (*seg).prev.cast_const() };
        }
    }

    #[inline]
    unsafe fn rewrite_word_slice(&self, slot: *mut usize) {
        let addr = unsafe { *slot };
        if self.in_to_space(addr) {
            let hdr = unsafe { *(addr as *const ObjectHeader) };
            #[cfg(feature = "checks")]
            assert!(
                !hdr.is_forwarded(),
                "GC invariant violation: raw untagged word root at {slot:p} pointed to flattened StringSliceObject at {addr:#x}"
            );
            #[cfg(not(feature = "checks"))]
            if hdr.is_forwarded() {
                unsafe {
                    *slot = hdr.forwarding_addr();
                }
            }
        }
    }

    #[inline]
    unsafe fn rewrite_value_slice(&self, slot: *mut Value) {
        let val = unsafe { *slot };
        if val.type_id() == tag::STRING_SLICE {
            let addr = val.payload.0;
            if self.in_to_space(addr) {
                let hdr = unsafe { *(addr as *const ObjectHeader) };
                if hdr.is_forwarded() {
                    unsafe {
                        (*slot).header = ValueHeader::new(tag::STRING);
                        (*slot).payload.0 = hdr.forwarding_addr();
                    }
                }
            }
        }
    }

    unsafe fn rewrite_object_slices(&self, addr: usize, hdr: ObjectHeader) {
        match hdr.type_id() {
            tag::INSTANCE => unsafe {
                let inst = addr as *mut InstanceObject;
                let slot_count = (*(*inst).class).slot_count();
                let slots = InstanceObject::slots_ptr(inst);
                for i in 0..slot_count {
                    self.rewrite_value_slice(slots.add(i));
                }
            },
            tag::ARRAY_STORAGE => unsafe {
                let storage = addr as *mut ArrayStorageObject;
                let data = ArrayStorageObject::data_ptr(storage);
                for i in 0..(*storage).cap {
                    self.rewrite_value_slice(data.add(i));
                }
            },
            tag::MAP_ENTRIES => unsafe {
                let entries_obj = addr as *mut MapEntriesObject;
                let entries = MapEntriesObject::entries_ptr(entries_obj);
                for i in 0..(*entries_obj).cap {
                    let entry = entries.add(i);
                    self.rewrite_value_slice(ptr::addr_of_mut!((*entry).key));
                    self.rewrite_value_slice(ptr::addr_of_mut!((*entry).val));
                }
            },
            tag::CELL => unsafe {
                let cell = addr as *mut CellObject;
                self.rewrite_value_slice(ptr::addr_of_mut!((*cell).value));
            },
            tag::TUPLE => unsafe {
                let tup = addr as *mut TupleObject;
                let slots = TupleObject::slots_ptr(tup);
                for i in 0..(*tup).len {
                    self.rewrite_value_slice(slots.add(i));
                }
            },
            tag::CLOSURE => unsafe {
                let clo = addr as *mut ClosureObject;
                let captures = ClosureObject::captures_ptr(clo);
                for i in 0..(*clo).capture_count {
                    self.rewrite_value_slice(captures.add(i));
                }
            },
            tag::BOUND_METHOD => unsafe {
                let bm = addr as *mut BoundMethodObject;
                self.rewrite_value_slice(ptr::addr_of_mut!((*bm).receiver));
            },
            tag::FUTURE => unsafe {
                let future = addr as *mut FutureObject;
                self.rewrite_value_slice(ptr::addr_of_mut!((*future).value));
                self.rewrite_value_slice(ptr::addr_of_mut!((*future).context));
            },
            _ => {}
        }
    }
}
