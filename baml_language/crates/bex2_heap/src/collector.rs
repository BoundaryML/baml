//! Stop-The-World Cheney two-space copying collector supporting multi-`OSWorker`
//! root collection, extensible `ExtraRootVisitor` hooks (for suspended `BexTask`
//! frames), `TombstoneObject` forwarding, and post-resume finalizers
//! (`RustInstanceObject`, `StringObject` / `StringSliceObject`, `BytesObject`,
//! `HostClosureObject`, and `InstanceObject` cleanup hooks).

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::atomic::Ordering,
};

use baml_heap2_types::{
    AnchorSegment, ArrayObject, ArrayStorageObject, BOUND_METHOD_FUNCTION_OFFSET,
    BOUND_METHOD_RECEIVER_OFFSET, BoundMethodObject, BytesObject, CLOSURE_FUNCTION_OFFSET,
    CellObject, ClassKind, ClassObject, CleanupFn, ClosureObject, EnumVariantObject, FutureObject,
    INSTANCE_CLASS_OFFSET, InstanceObject, MapEntriesObject, MapObject, Object, ObjectHeader,
    ObjectLayout, REALIZED_FUNCTION_FUNCTION_OFFSET, ROOT_IS_VALUE, RUST_INSTANCE_CLASS_OFFSET,
    RUST_INSTANCE_PAYLOAD_OFFSET, RealizedFunctionObject, RustInstanceData, RustInstanceObject,
    STACK_MAP_VALUE, SharedStr, StringObject, StringSliceObject, ThinArc, ThinPtr, TombstoneObject,
    TupleObject, VALUE_ALIGN, Value, WORD_SIZE, checked_align_up_16, tag,
};
#[cfg(feature = "checks")]
use baml_heap2_types::{ObjectHeaderFlags, TYPE_ID_MASK};

use crate::{
    heap::{Heap, SPACE_PER_LIVE},
    space::{Space, next_space_size_for},
    stack_maps::StackMaps,
};

const _: () = assert!(std::mem::size_of::<Option<ThinPtr<Object>>>() == WORD_SIZE);

/// Maps an [`ObjectLayout`] discriminant to its corresponding dense `tag::*` ID,
/// or `None` for [`ObjectLayout::Tombstone`].
#[inline]
pub const fn layout_to_tag(layout: ObjectLayout) -> Option<u32> {
    match layout {
        ObjectLayout::Tombstone => None,
        ObjectLayout::Instance => Some(tag::INSTANCE),
        ObjectLayout::RustInstance => Some(tag::RUST_INSTANCE),
        ObjectLayout::Array => Some(tag::ARRAY),
        ObjectLayout::ArrayStorage => Some(tag::ARRAY_STORAGE),
        ObjectLayout::Map => Some(tag::MAP),
        ObjectLayout::MapEntries => Some(tag::MAP_ENTRIES),
        ObjectLayout::MapIndex => Some(tag::MAP_INDEX),
        ObjectLayout::String => Some(tag::STRING),
        ObjectLayout::SmolString => Some(tag::SMOL_STRING),
        ObjectLayout::StringSlice => Some(tag::STRING_SLICE),
        ObjectLayout::Type => Some(tag::TYPE),
        ObjectLayout::RawFunction => Some(tag::RAW_FUNCTION),
        ObjectLayout::RealizedFunction => Some(tag::REALIZED_FUNCTION),
        ObjectLayout::Closure => Some(tag::CLOSURE),
        ObjectLayout::BoundMethod => Some(tag::BOUND_METHOD),
        ObjectLayout::HostClosure => Some(tag::HOST_CLOSURE),
        ObjectLayout::Cell => Some(tag::CELL),
        ObjectLayout::Future => Some(tag::FUTURE),
        ObjectLayout::BigInt => Some(tag::BIGINT),
        ObjectLayout::Bytes => Some(tag::BYTES),
        ObjectLayout::Tuple => Some(tag::TUPLE),
        ObjectLayout::EnumVariant => Some(tag::ENUM_VARIANT),
        ObjectLayout::Class => Some(tag::CLASS),
        ObjectLayout::Enum => Some(tag::ENUM),
        ObjectLayout::Interface => Some(tag::INTERFACE),
        ObjectLayout::ImplRule => Some(tag::IMPL_RULE),
        ObjectLayout::ImplRuleTable => Some(tag::IMPL_RULE_TABLE),
        ObjectLayout::Package => Some(tag::PACKAGE),
    }
}

/// Visitor passed to an optional [`ExtraRootVisitorFn`] callback so external
/// subsystems (such as `bex2_scheduler` walking suspended `BexTask` frames)
/// participate in Cheney copying.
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
    /// Unreachable `RustInstanceObject` destructors `(drop_fn, data)`.
    pub raw_drops: Vec<(unsafe extern "C" fn(*mut c_void), *mut c_void)>,
    /// Unreachable `StringObject` / `StringSliceObject` `SharedStr` handles.
    pub shared_str_drops: Vec<SharedStr>,
    /// Unreachable `BytesObject` `ThinArc<[u8]>` handles.
    pub bytes_arc_drops: Vec<ThinArc<[u8]>>,
    /// Count of objects entombed directly during sweep (e.g. `HostClosureObject`).
    pub entombed_count: usize,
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
        self.raw_drops.len()
            + self.shared_str_drops.len()
            + self.bytes_arc_drops.len()
            + self.entombed_count
            + self.instance_cleanups.len()
    }

    /// Executes all non-BAML drops (`RustInstanceData` destructors, `SharedStr`
    /// drops, and `ThinArc<[u8]>` drops) outside the Stop-The-World pause.
    pub fn run_native_drops(&mut self) {
        for (drop_fn, data) in self.raw_drops.drain(..) {
            unsafe { drop_fn(data) };
        }
        self.shared_str_drops.clear();
        self.bytes_arc_drops.clear();
    }
}

/// Computes the exact 16-byte-aligned byte size of any live heap object at `addr`
/// using [`baml_heap2_types::Ref::size_in_bytes`].
pub unsafe fn object_byte_size(addr: usize) -> usize {
    let ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    unsafe { ptr.as_ref() }.size_in_bytes()
}

/// Runs a full Stop-The-World Cheney collection across all workers, ensuring at
/// least `needed` bytes remain free in the new active semi-space.
///
/// Releases physical pages of `heap.spare` immediately after every flip when
/// larger than [`crate::space::LINEAR_GROWTH_THRESHOLD`].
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
        raw_drops: Vec::new(),
        shared_str_drops: Vec::new(),
        bytes_arc_drops: Vec::new(),
        entombed_count: 0,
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

#[inline]
unsafe fn read_forwarded(addr: usize) -> Option<ThinPtr<Object>> {
    let hdr = unsafe { *(addr as *const ObjectHeader) };
    if hdr.layout == ObjectLayout::Tombstone {
        let tomb = addr as *const TombstoneObject;
        unsafe { (*tomb).forward }
    } else {
        None
    }
}

#[inline]
unsafe fn resolve_class_ptr(
    class: ThinPtr<ClassObject>,
    from_start: usize,
    from_end: usize,
) -> ThinPtr<ClassObject> {
    let addr = class.addr().as_ptr() as usize;
    if addr >= from_start
        && addr < from_end
        && let Some(fwd) = unsafe { read_forwarded(addr) }
    {
        return unsafe { fwd.cast::<ClassObject>() };
    }
    class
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
        to_end,
        to_alloc: to_start,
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

    // 3. Walk optional external roots (e.g., suspended BexTask stacks & PackageInitTable).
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
    let mut scan_ptr = to_start;
    while scan_ptr < copier.to_alloc {
        let obj_size = unsafe { copier.scan_object(scan_ptr) };
        debug_assert!(obj_size >= VALUE_ALIGN && obj_size % VALUE_ALIGN == 0);
        scan_ptr += obj_size;
    }

    // 4b. Revive unreachable cleanup-registered InstanceObjects into to-space and
    // Cheney-scan their transitive graphs BEFORE sweeping droppable objects.
    // Removing them from `cleanup_instances` guarantees each instance finalizes at most once.
    {
        let mut cleanup_guard = heap.cleanup_instances.lock().unwrap();
        let mut surviving_cleanup = Vec::new();
        let mut dead_cleanups: Vec<(CleanupFn, usize, bool)> = Vec::new();
        for old_ptr in cleanup_guard.drain(..) {
            let addr = old_ptr.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    surviving_cleanup.push(unsafe { fwd.cast::<InstanceObject>() });
                } else {
                    let class = unsafe { *old_ptr.as_ref().class() };
                    let real_class = unsafe { resolve_class_ptr(class, from_start, from_end) };
                    let class_ref = unsafe { real_class.as_ref() };
                    if let Some(cleanup_fn) = class_ref.hooks().cleanup {
                        let is_panic = class_ref.kind().contains(ClassKind::PANIC);
                        dead_cleanups.push((cleanup_fn, addr, is_panic));
                    }
                }
            } else {
                surviving_cleanup.push(old_ptr);
            }
        }
        *cleanup_guard = surviving_cleanup;
        drop(cleanup_guard);

        for (cleanup_fn, addr, is_panic) in dead_cleanups {
            let new_addr = unsafe { copier.copy_object(addr) };
            let mut val = Value::from_ptr(tag::INSTANCE, new_addr as *const u8);
            if is_panic {
                val = val.with_panic();
            }
            pending.instance_cleanups.push((cleanup_fn, val));
        }

        while scan_ptr < copier.to_alloc {
            let obj_size = unsafe { copier.scan_object(scan_ptr) };
            debug_assert!(obj_size >= VALUE_ALIGN && obj_size % VALUE_ALIGN == 0);
            scan_ptr += obj_size;
        }
    }

    // 5. Sweep unified `droppable_objects` list (`String`, `StringSlice`, `Bytes`,
    // `RustInstance`, `HostClosure`): keep forwarded pointers and extract unreachable
    // Rust-owned resources into `pending` (so user drop functions and off-heap
    // deallocations run AFTER resuming the world, never during STW).
    let mut live_ext_bytes = 0usize;
    let mut live_owned = 0usize;
    {
        let mut drop_guard = heap.droppable_objects.lock().unwrap();
        let mut surviving = Vec::new();
        for old_ptr in drop_guard.drain(..) {
            let addr = old_ptr.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    let fwd_addr = fwd.addr().as_ptr() as usize;
                    let fwd_hdr = unsafe { *(fwd_addr as *const ObjectHeader) };
                    match fwd_hdr.layout {
                        ObjectLayout::String => {
                            #[allow(clippy::cast_possible_truncation)]
                            let len =
                                unsafe { (*(fwd_addr as *const StringObject)).byte_len } as usize;
                            live_ext_bytes = live_ext_bytes.saturating_add(len);
                        }
                        ObjectLayout::Bytes => {
                            #[allow(clippy::cast_possible_truncation)]
                            let len = unsafe { (*(fwd_addr as *const BytesObject)).len } as usize;
                            live_ext_bytes = live_ext_bytes.saturating_add(len);
                        }
                        ObjectLayout::RustInstance => {
                            live_owned += 1;
                        }
                        _ => {}
                    }
                    surviving.push(fwd);
                } else {
                    // Unreachable in from-space: extract owned resources into `pending`
                    // and entomb the old slot before `from_space` is released.
                    let hdr = unsafe { *(addr as *const ObjectHeader) };
                    match hdr.layout {
                        ObjectLayout::RustInstance => unsafe {
                            let payload =
                                (addr + RUST_INSTANCE_PAYLOAD_OFFSET) as *mut RustInstanceData;
                            let drop_fn = (*payload).drop_fn.take();
                            let data = (*payload).data;
                            (*payload).data = ptr::null_mut();
                            if let Some(f) = drop_fn
                                && !data.is_null()
                            {
                                pending.raw_drops.push((f, data));
                            }
                            old_ptr.as_mut().entomb();
                        },
                        ObjectLayout::String => unsafe {
                            let s = addr as *mut StringObject;
                            if let Some(text) = (*s).text.take() {
                                pending.shared_str_drops.push(text);
                            }
                            old_ptr.as_mut().entomb();
                        },
                        ObjectLayout::StringSlice => unsafe {
                            let ss = addr as *mut StringSliceObject;
                            if let Some(text) = (*ss).text.take() {
                                pending.shared_str_drops.push(text);
                            }
                            old_ptr.as_mut().entomb();
                        },
                        ObjectLayout::Bytes => unsafe {
                            let b = addr as *mut BytesObject;
                            if let Some(text) = (*b).text.take() {
                                pending.bytes_arc_drops.push(text);
                            }
                            old_ptr.as_mut().entomb();
                        },
                        ObjectLayout::Tombstone => {}
                        _ => unsafe {
                            old_ptr.as_mut().entomb();
                            pending.entombed_count += 1;
                        },
                    }
                }
            } else {
                // Non-from-space droppable object: keep and account.
                let hdr = unsafe { *(addr as *const ObjectHeader) };
                match hdr.layout {
                    ObjectLayout::String => {
                        #[allow(clippy::cast_possible_truncation)]
                        let len = unsafe { (*(addr as *const StringObject)).byte_len } as usize;
                        live_ext_bytes = live_ext_bytes.saturating_add(len);
                    }
                    ObjectLayout::Bytes => {
                        #[allow(clippy::cast_possible_truncation)]
                        let len = unsafe { (*(addr as *const BytesObject)).len } as usize;
                        live_ext_bytes = live_ext_bytes.saturating_add(len);
                    }
                    ObjectLayout::RustInstance => {
                        live_owned += 1;
                    }
                    _ => {}
                }
                surviving.push(old_ptr);
            }
        }
        *drop_guard = surviving;
    }
    heap.owned_live_after_gc
        .store(live_owned, Ordering::Relaxed);
    heap.owned_since_gc.store(0, Ordering::Relaxed);
    heap.external_bytes_live
        .store(live_ext_bytes, Ordering::Relaxed);
    heap.external_bytes_since_gc.store(0, Ordering::Relaxed);

    // 6. Swap active semi-space and release physical pages on large `old_space`s
    // (> 32 MiB) so big idle spare spaces hold 0 bytes of physical RAM between GCs
    // while hot <= 32 MiB spaces avoid per-flip kernel zero-page-fault overhead.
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

struct Copier {
    from_start: usize,
    from_end: usize,
    to_end: usize,
    to_alloc: usize,
}

impl Copier {
    #[inline]
    fn in_from_space(&self, addr: usize) -> bool {
        addr >= self.from_start && addr < self.from_end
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
                    val.raw_header() & !(TYPE_ID_MASK as u64),
                    0,
                    "GC invariant violation: stray upper bits in immediate header {:#x} at {slot:p}",
                    val.raw_header()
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

        let addr = val.as_ptr_unchecked() as usize;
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
            let real_hdr = if target_hdr.layout == ObjectLayout::Tombstone {
                let fwd = unsafe { (*(addr as *const TombstoneObject)).forward }
                    .expect("GC invariant violation: freed Tombstone referenced by live Value");
                unsafe { *(fwd.addr().as_ptr().cast::<ObjectHeader>()) }
            } else {
                target_hdr
            };
            assert!(
                !real_hdr.flags.contains(ObjectHeaderFlags::LOCKED),
                "GC invariant violation: LOCKED flag still set on object header {real_hdr:?} during Stop-The-World GC at {slot:p}"
            );
            assert_eq!(
                layout_to_tag(real_hdr.layout),
                Some(val.type_id()),
                "GC invariant violation: value tag {} mismatches object layout {:?} at {slot:p}",
                val.type_id(),
                real_hdr.layout
            );
        }

        if !self.in_from_space(addr) {
            return;
        }

        let new_addr = unsafe { self.copy_object(addr) };
        let [hdr_word, _] = val.to_words();
        unsafe {
            *slot = Value::from_words([hdr_word, new_addr as u64]);
        }
    }

    unsafe fn copy_object(&mut self, old_addr: usize) -> usize {
        if let Some(fwd) = unsafe { read_forwarded(old_addr) } {
            return fwd.addr().as_ptr() as usize;
        }

        let size = unsafe { object_byte_size(old_addr) };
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
            let old_obj = ThinPtr::<Object>::from_addr(NonNull::new_unchecked(old_addr as *mut ()));
            let new_obj = ThinPtr::<Object>::from_addr(NonNull::new_unchecked(new_addr as *mut ()));
            old_obj.as_mut().forward(new_obj);
        }
        new_addr
    }

    /// Scans one object already residing in to-space and returns its byte size.
    unsafe fn scan_object(&mut self, addr: usize) -> usize {
        let hdr = unsafe { *(addr as *const ObjectHeader) };
        let size = unsafe { object_byte_size(addr) };

        match hdr.layout {
            ObjectLayout::Instance => unsafe {
                self.forward_word((addr + INSTANCE_CLASS_OFFSET) as *mut usize);
                let inst =
                    ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(addr as *mut ()));
                let inst_ref = inst.as_ref();
                let slot_count =
                    usize::from(*inst_ref.type_args()) + usize::from(*inst_ref.fields());
                let slots = InstanceObject::slots_ptr_raw(addr as *mut u8);
                for i in 0..slot_count {
                    self.forward_value((*slots.add(i)).as_ptr(), false);
                }
            },
            ObjectLayout::RustInstance => unsafe {
                self.forward_word((addr + RUST_INSTANCE_CLASS_OFFSET) as *mut usize);
                let ri = ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                    addr as *mut (),
                ));
                let type_args = usize::from(*ri.as_ref().type_args());
                let slots = RustInstanceObject::slots_ptr_raw(addr as *mut u8);
                for i in 0..type_args {
                    self.forward_word(slots.add(i).cast::<usize>());
                }
            },
            ObjectLayout::Array => unsafe {
                let arr = addr as *mut ArrayObject;
                self.forward_word((&raw mut (*arr).ty).cast::<usize>());
                self.forward_word((&raw mut (*arr).ptr).cast::<usize>());
                // Clear dead tail slots `storage.data[arr.len..storage.capacity]` to `Value::NULL`
                // during Stop-The-World GC (zero concurrent wait-free readers). Because
                // `array_pop` intentionally leaves the popped slot untouched for concurrent
                // `array_get` snapshots, clearing dead tails here before `ArrayStorage` is
                // scanned guarantees popped elements are never kept alive past this cycle.
                if let Some(storage) = (*arr).ptr {
                    #[allow(clippy::cast_possible_truncation)]
                    let len = (*arr).len as usize;
                    #[allow(clippy::cast_possible_truncation)]
                    let cap = *storage.as_ref().capacity() as usize;
                    if len < cap {
                        let data =
                            ArrayStorageObject::data_ptr_raw(storage.addr().as_ptr().cast::<u8>());
                        for i in len..cap {
                            *(*data.add(i)).as_ptr() = Value::NULL;
                        }
                    }
                }
            },
            ObjectLayout::ArrayStorage => unsafe {
                let storage = ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    addr as *mut (),
                ));
                #[allow(clippy::cast_possible_truncation)]
                let cap = *storage.as_ref().capacity() as usize;
                let data = ArrayStorageObject::data_ptr_raw(addr as *mut u8);
                for i in 0..cap {
                    self.forward_value((*data.add(i)).as_ptr(), false);
                }
            },
            ObjectLayout::Map => unsafe {
                let map = addr as *mut MapObject;
                self.forward_word((&raw mut (*map).key_ty).cast::<usize>());
                self.forward_word((&raw mut (*map).value_ty).cast::<usize>());
                self.forward_word((&raw mut (*map).entries).cast::<usize>());
                self.forward_word((&raw mut (*map).index).cast::<usize>());
            },
            ObjectLayout::MapEntries => unsafe {
                let entries =
                    ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(addr as *mut ()));
                #[allow(clippy::cast_possible_truncation)]
                let cap = *entries.as_ref().capacity() as usize;
                let records = MapEntriesObject::records_ptr_raw(addr as *mut u8);
                for i in 0..cap {
                    let rec = records.add(i);
                    self.forward_value((*rec).key.as_ptr(), false);
                    self.forward_value((*rec).value.as_ptr(), false);
                }
            },
            ObjectLayout::Cell => unsafe {
                let cell = addr as *mut CellObject;
                self.forward_value((*cell).value.as_ptr(), false);
            },
            ObjectLayout::Future => unsafe {
                let future = addr as *mut FutureObject;
                self.forward_value((*future).value.as_ptr(), false);
                self.forward_word((&raw mut (*future).trace).cast::<usize>());
            },
            ObjectLayout::Closure => unsafe {
                self.forward_word((addr + CLOSURE_FUNCTION_OFFSET) as *mut usize);
                let clo =
                    ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(addr as *mut ()));
                let count = *clo.as_ref().capture_count() as usize;
                let captures = ClosureObject::captures_ptr_raw(addr as *mut u8);
                for i in 0..count {
                    self.forward_value((*captures.add(i)).as_ptr(), false);
                }
            },
            ObjectLayout::BoundMethod => unsafe {
                self.forward_word((addr + BOUND_METHOD_FUNCTION_OFFSET) as *mut usize);
                self.forward_value((addr + BOUND_METHOD_RECEIVER_OFFSET) as *mut Value, false);
                let bm = ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(
                    addr as *mut (),
                ));
                let type_arg_count = bm.as_ref().type_args().len();
                let args = BoundMethodObject::type_args_ptr_raw(addr as *mut u8);
                for i in 0..type_arg_count {
                    self.forward_word(args.add(i).cast::<usize>());
                }
            },
            ObjectLayout::RealizedFunction => unsafe {
                self.forward_word((addr + REALIZED_FUNCTION_FUNCTION_OFFSET) as *mut usize);
                let rf = ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(
                    addr as *mut (),
                ));
                let type_arg_count = rf.as_ref().type_args().len();
                let args = RealizedFunctionObject::type_args_ptr_raw(addr as *mut u8);
                for i in 0..type_arg_count {
                    self.forward_word(args.add(i).cast::<usize>());
                }
            },
            ObjectLayout::Tuple => unsafe {
                let tup =
                    ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(addr as *mut ()));
                let len = *tup.as_ref().len() as usize;
                let slots = TupleObject::data_ptr_raw(addr as *mut u8);
                for i in 0..len {
                    let slot = slots.add(i);
                    self.forward_word((&raw mut (*slot).ty).cast::<usize>());
                    self.forward_value(&raw mut (*slot).value, false);
                }
            },
            ObjectLayout::EnumVariant => unsafe {
                let ev = addr as *mut EnumVariantObject;
                self.forward_word((&raw mut (*ev).owner).cast::<usize>());
            },
            // Pointer-free inside the Cheney semi-space (`String`, `StringSlice`,
            // `Bytes`, `HostClosure` own non-moving off-heap `ThinArc` allocations
            // swept via `heap.droppable_objects`).
            ObjectLayout::SmolString
            | ObjectLayout::String
            | ObjectLayout::StringSlice
            | ObjectLayout::Bytes
            | ObjectLayout::BigInt
            | ObjectLayout::MapIndex
            | ObjectLayout::HostClosure
            | ObjectLayout::RawFunction
            | ObjectLayout::Class
            | ObjectLayout::Enum
            | ObjectLayout::Interface
            | ObjectLayout::ImplRule
            | ObjectLayout::ImplRuleTable
            | ObjectLayout::Type
            | ObjectLayout::Package => {}
            ObjectLayout::Tombstone => {
                panic!("GC scan encountered Tombstone in to-space at {addr:#x}");
            }
        }

        size
    }
}
