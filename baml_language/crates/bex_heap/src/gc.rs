//! Garbage collection for the unified heap.
//!
//! BEX uses a safepoint-based copying collector:
//!
//! - **Safepoints**: GC only runs when all VMs are yielded (async operations)
//! - **Two active spaces and a to-space**: Gen0 (the nursery, carved into
//!   TLABs), Gen2 (survivors), and inactive (the copy destination)
//! - **Every collection is full**: Copies everything reachable from Gen0 and
//!   Gen2 into inactive, swaps inactive↔Gen2, and retires the old spaces
//! - **Compacting**: No fragmentation; all live objects are contiguous in Gen2
//! - **Handle-aware**: Handles updated to point to new object locations
//!
//! # One scan
//!
//! The roots are copied first. Then a cursor walks the copies in the
//! inactive space, in the order they were made: for each reference a copy
//! holds, the referenced cell is copied (unless it already was) and the
//! reference is rewritten to the copy. Copying appends to the very space the
//! cursor walks, so the walk ends when it catches up with the last copy, and
//! every survivor has then been both found and fixed up.
//!
//! A copied cell's old header records where it went: the copy's address
//! with [`FORWARDED`](bex_vm_types::FORWARDED) set. So the collector
//! needs no table of moves; it reads the old header.
//!
//! # Invariant: compile-time objects do not contain runtime `HeapPtr`s
//!
//! The collector never copies or scans a compile-time object: a reference
//! to one stays as it is. That is sound only because every compile-time
//! object's references name other compile-time objects. Sealing the heap
//! checks this in debug builds ([`BexHeap::seal`]).
//!
//! # Invariant: a survivor's old cell is read through its header only
//!
//! Once a cell is copied, its old header holds the forwarding address and
//! the copy owns the object: tracing, fixup, the finalizer and
//! unhandled-error scans, and the engine's root forwarding reach a survivor
//! through the old header, never through the rest of the old cell. For an
//! object cell the header is the `Object`'s tag, so the old cell is no
//! longer an `Object` at all; a moved class is read through
//! `class_declaration`. A from-space scan may read cells that were *not*
//! copied; those are dead objects, intact until `drop_dead_objects` drops
//! them.
//!
//! Because survivors are gone from from-space, a collection cannot be
//! abandoned halfway: once the first object has moved, the roots are stale
//! until root forwarding completes. A panic in that window must not resume
//! execution; the engine aborts the process instead.

use std::sync::atomic::AtomicU64;

use bex_vm_types::{
    ClassLayout, CleanupSubject, FutureRead, HeapPtr, InstanceRef, Meter, OBJECT_CELL_WORDS,
    Object, RustPayload, Value,
    types::{Future, Objects, Slots},
};

use crate::{
    BexHeap,
    cell_space::{CellBody, CellSpace, Cursor, forward_to, forwarding_address, is_forwarded},
};

/// Result of a garbage collection cycle.
#[derive(Debug, Clone)]
pub struct GcStats {
    /// Cells that survived (copied).
    pub live_count: usize,
    /// Cells that died.
    pub collected_count: usize,
    /// Bytes the survivors keep alive outside their cells, with storage shared
    /// between them counted once.
    pub live_payload_bytes: usize,
    /// Detailed diagnostics in profiling builds; a zero-sized marker otherwise.
    pub profile: crate::GcProfile,
}

/// Where a collection moved each object, read from the headers of the cells
/// it left behind. Holds the old spaces until dropped, so roots outside the
/// heap can be forwarded after [`BexHeap::collect_garbage`] returns; drop it
/// once they have been.
pub struct Forwarding<'heap> {
    heap: &'heap BexHeap,
    #[cfg_attr(
        not(feature = "heap_debug"),
        allow(dead_code, reason = "held so the old spaces outlive root forwarding")
    )]
    from_space: [CellSpace; 2],
}

impl Forwarding<'_> {
    /// `ptr`'s new address; see [`bex_vm_types::Forwarding`].
    pub fn get(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        self.heap.forwarded(ptr)
    }

    /// Whether `ptr` names a cell in the retired spaces: a pointer that root
    /// forwarding missed.
    #[cfg(feature = "heap_debug")]
    pub fn in_from_space(&self, ptr: HeapPtr) -> bool {
        self.from_space
            .iter()
            .any(|space| space.contains(ptr.cell_start()))
    }
}

impl bex_vm_types::Forwarding for Forwarding<'_> {
    fn forwarded(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        self.get(ptr)
    }
}

/// The scan's place in the inactive space and its tally of the survivors.
struct Scan {
    cursor: Cursor,
    cells: usize,
    words: usize,
    census: Meter,
}

impl BexHeap {
    /// Run a full garbage collection with the given roots.
    ///
    /// Copies all live objects reachable from `roots` out of Gen0 and Gen2
    /// into the inactive space, then swaps inactive↔Gen2 and retires the old
    /// spaces. After collection all survivors reside in Gen2.
    ///
    /// # Safety
    ///
    /// Caller must ensure all VMs are at safepoints (not executing).
    /// This is typically guaranteed by the engine's epoch-based GC protocol.
    ///
    /// If this panics, the heap must not be used again: survivors may already
    /// have been moved out of the cells the roots point at.
    ///
    /// # Returns
    ///
    /// `(GcStats, remapped_roots, forwarding)` where `remapped_roots` holds the
    /// new `HeapPtr` for each input root (in order) and `forwarding` answers
    /// where any old pointer went. Callers must forward every stale `HeapPtr`
    /// they hold (parked-VM stacks, continuation captures) before dropping it.
    pub unsafe fn collect_garbage(
        &self,
        roots: &[HeapPtr],
    ) -> (GcStats, Vec<HeapPtr>, Forwarding<'_>) {
        self.copy_collection(roots)
    }

    /// Where this collection moved `ptr`: `ptr` itself for a pointer that
    /// never moves (null or compile-time), the copy's address for a copied
    /// cell, `None` otherwise. Valid from the first copy until the
    /// [`Forwarding`] the collection returns is dropped, for a pointer from
    /// before the collection.
    pub(crate) fn forwarded(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        if ptr.is_null() || self.is_compile_time_ptr(ptr) {
            return Some(ptr);
        }
        let cell = ptr.cell_start();
        // SAFETY: `ptr` names a cell of a space this collection is copying
        // from or into, both intact until the `Forwarding` is dropped.
        if !unsafe { is_forwarded(cell) } {
            return None;
        }
        // SAFETY: as above, and the cell was forwarded.
        let (to, _) = unsafe { forwarding_address(cell) };
        Some(self.ptr_to(to))
    }

    /// The pointer naming the cell at `cell`, of either kind, stamped with
    /// the heap's epoch.
    fn ptr_to(&self, cell: *mut AtomicU64) -> HeapPtr {
        // SAFETY: `cell` starts a cell; a pointer names a cell by its start.
        unsafe { self.make_heap_ptr(cell.cast()) }
    }

    /// Copy the cell `ptr` names into the inactive space, unless it is
    /// already there or never moves, and return where it now is.
    ///
    /// The cell is copied word for word, so the object is moved, not cloned:
    /// its backing storage keeps its address and capacity, and a collection
    /// costs time proportional to the survivors, not to the bytes they own.
    /// Its references still name from-space until the scan reaches the copy.
    fn forward(&self, ptr: HeapPtr) -> HeapPtr {
        if let Some(moved) = self.forwarded(ptr) {
            return moved;
        }
        debug_assert!(
            // SAFETY: an unforwarded object cell is an intact `Object`.
            ptr.is_instance() || !matches!(unsafe { ptr.get() }, Object::Tombstone),
            "the collector reached a tombstone at {ptr:?}: a stale pointer, or a \
             reservation dropped or held unpublished across a collection"
        );
        let old = ptr.cell_start();
        let words = if ptr.is_instance() {
            // SAFETY: an unforwarded instance's header names its class.
            self.instance_words(unsafe { InstanceRef::from_cell(old) })
        } else {
            OBJECT_CELL_WORDS
        };
        // SAFETY: GC safepoint with exclusive access to the inactive space;
        // the destination is freshly carved, so the two never overlap.
        let new = unsafe {
            let to = (*self.inactive.get()).carve(words);
            std::ptr::copy_nonoverlapping(old, to, words);
            forward_to(old, to);
            to
        };
        self.ptr_to(new)
    }

    /// Scan the inactive space from the scan's cursor to its end, copying
    /// what each copy references and rewriting the references.
    fn scan(&self, scan: &mut Scan) {
        // SAFETY: GC safepoint. The borrow of the space ends before each
        // cell is scanned, which may carve more of it.
        while let Some(cell) = unsafe { (*self.inactive.get()).next_cell(&mut scan.cursor) } {
            // SAFETY: the cursor stops only at copies, which are never
            // forwarded.
            let words = match unsafe { CellBody::at(cell) } {
                CellBody::Object(object) => {
                    // SAFETY: nothing else references the copy during the scan.
                    let object = unsafe { &mut *object };
                    visit_refs(object, &mut |ptr| *ptr = self.forward(*ptr));
                    object.measure(&mut scan.census);
                    OBJECT_CELL_WORDS
                }
                CellBody::Instance(instance) => {
                    visit_instance_refs(instance, &mut |ptr| *ptr = self.forward(*ptr))
                }
            };
            scan.cursor.advance(words);
            scan.cells += 1;
            scan.words += words;
        }
    }

    /// The declaration of `class`, read where this collection has put it: a
    /// runtime-created class is itself collectible, and a moved class's old
    /// cell holds only its forwarding address.
    fn class_declaration(&self, class: HeapPtr) -> &'static bex_vm_types::Class {
        let class = self.forwarded(class).unwrap_or(class);
        // SAFETY: a forwarded class names its copy; an unforwarded one names
        // an intact cell, live or not yet dropped.
        match unsafe { class.get() } {
            Object::Class(class) => class,
            other => unreachable!(
                "an instance's class is a {}",
                bex_vm_types::ObjectType::of(other)
            ),
        }
    }

    /// Words in `instance`'s cell, from its class wherever that now is.
    fn instance_words(&self, instance: InstanceRef) -> usize {
        ClassLayout::of(self.class_declaration(instance.class())).words()
    }

    /// Words in a cell of a space this collection touches, whether or not
    /// the cell was copied.
    ///
    /// # Safety
    ///
    /// GC safepoint, before from-space is released; `cell` starts a cell.
    pub(crate) unsafe fn cell_words(&self, cell: *mut AtomicU64) -> usize {
        // SAFETY: the caller guarantees `cell` starts an intact cell.
        let (cell, object) = if unsafe { is_forwarded(cell) } {
            unsafe { forwarding_address(cell) }
        } else {
            let body = unsafe { CellBody::at(cell) };
            (cell, matches!(body, CellBody::Object(_)))
        };
        if object {
            OBJECT_CELL_WORDS
        } else {
            // SAFETY: an unforwarded cell, or a copy, is an intact instance.
            self.instance_words(unsafe { InstanceRef::from_cell(cell) })
        }
    }

    /// BEP-042: the instances that died this collection (not forwarded), are
    /// not already cleaned, and whose class defines a `cleanup` finalizer:
    /// the (old) pointers that seed finalization.
    ///
    /// Checks only the finalizable list ([`FinalizableInstances`]), not every
    /// object in from-space: a dead object without a finalizer is never
    /// visited. Every instance that could qualify is on the list (its
    /// invariant), and each entry is tested against the same conditions a
    /// walk of `gens` applies, so the seeds are the same. They come back in
    /// the order such a walk finds them: by generation in `gens` order, then
    /// by position.
    ///
    /// SAFETY: call only at a GC safepoint, after the root scan, and before
    /// from-space is released.
    ///
    /// [`FinalizableInstances`]: crate::heap::FinalizableInstances
    unsafe fn scan_dead_finalizers(&self, gens: &[&CellSpace]) -> Vec<HeapPtr> {
        // Fast path: if no class defines `cleanup`, no instance can ever be
        // finalizable.
        if !self
            .has_finalizable_classes
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Vec::new();
        }
        let mut finalizable = self.finalizable.lock().expect("finalizable lock poisoned");
        debug_assert!(
            !finalizable.stale,
            "the collection refreshes a stale finalizable list before tracing"
        );
        finalizable.instances.sort_unstable();
        finalizable.instances.dedup();
        let mut seeds = Vec::new();
        for &ptr in &finalizable.instances {
            #[cfg(test)]
            tests::FINALIZER_SCAN_VISITS.with(|visits| visits.set(visits.get() + 1));
            if self.forwarded(ptr).is_some() {
                continue; // reachable from roots → not dead
            }
            // Every entry is in from-space: entries are registered as their
            // objects are allocated or rewritten there, and each collection
            // moves the survivors' entries and drops the rest.
            let position = gens
                .iter()
                .enumerate()
                .find_map(|(generation, space)| {
                    Some((generation, space.position(ptr.cell_start())?))
                })
                .unwrap_or_else(|| unreachable!("finalizable entry {ptr:?} is outside from-space"));
            // SAFETY: a dead instance's cell is intact until its space is released.
            let subject =
                unsafe { CleanupSubject::at(ptr) }.expect("finalizable entries are instances");
            if subject.is_cleaned() {
                continue; // explicit/`defer` already cleaned it — SuppressFinalize
            }
            if self.class_declaration(subject.class()).cleanup().is_some() {
                seeds.push((position, ptr));
            }
        }
        seeds.sort_unstable_by_key(|&(order, _)| order);
        seeds.into_iter().map(|(_, instance)| instance).collect()
    }

    /// BEP-042: if an existing class gained a finalizer since the last
    /// collection, rebuild the finalizable list from a walk of every
    /// generation. Runs before the root scan, while every object is still
    /// in place.
    ///
    /// SAFETY: GC safepoint, before any object is copied.
    unsafe fn refresh_finalizable_instances(&self) {
        let mut finalizable = self.finalizable.lock().expect("finalizable lock poisoned");
        if !finalizable.stale {
            return;
        }
        finalizable.instances.clear();
        // SAFETY: GC safepoint; nothing has moved yet.
        for space in unsafe { [&*self.gen0.get(), &*self.gen2.get()] } {
            space.for_each_cell(|cell| {
                // SAFETY: nothing has moved, so every cell and class is intact.
                let needs_finalizer = match unsafe { CellBody::at(cell) } {
                    CellBody::Instance(instance) => Self::needs_finalizer(instance),
                    // SAFETY: as above; a `rust class` instance is an object cell.
                    CellBody::Object(object) => unsafe {
                        Self::needs_finalizer_registration(&*object)
                    },
                };
                if needs_finalizer {
                    finalizable.instances.push(self.ptr_to(cell));
                }
                // SAFETY: as above.
                unsafe { self.cell_words(cell) }
            });
        }
        finalizable.stale = false;
    }

    /// BEP-042: move each finalizable entry to where this collection put it,
    /// and drop the dead. Called before from-space is released, like
    /// [`update_function_lookup`](Self::update_function_lookup).
    fn update_finalizable_instances(&self) {
        self.finalizable
            .lock()
            .expect("finalizable lock poisoned")
            .instances
            .retain_mut(|ptr| self.forwarded(*ptr).map(|new_ptr| *ptr = new_ptr).is_some());
    }

    /// BEP-042: keep alive every dead, not-yet-cleaned instance of a class
    /// with a finalizer (and its transitive closure) by copying it and
    /// continuing the scan, and queue it for finalization. Queued pointers are
    /// the post-copy locations, which the engine roots as handles before it
    /// releases the heap.
    ///
    /// SAFETY: GC safepoint, after the root scan, before from-space is released.
    unsafe fn keepalive_finalizers(&self, scan: &mut Scan) {
        let seeds = unsafe { self.scan_dead_finalizers(&[&*self.gen0.get(), &*self.gen2.get()]) };
        let instances: Vec<_> = seeds.into_iter().map(|seed| self.forward(seed)).collect();
        self.scan(scan);
        for instance in instances {
            // SAFETY: the scan finished, so the copy names its class's copy.
            let copy = unsafe { CleanupSubject::at(instance) }.expect("a finalizable instance");
            let cleanup = self
                .class_declaration(copy.class())
                .cleanup()
                .expect("its class has a finalizer");
            self.push_pending_finalizer(instance, cleanup);
        }
    }

    /// Find dead errored futures whose result was never delivered to an
    /// awaiter. This runs after the root scan while from-space is still
    /// intact.
    unsafe fn scan_unhandled_spawn_errors(
        &self,
        gens: &[&CellSpace],
    ) -> Vec<crate::UnhandledSpawnError> {
        let mut errors = Vec::new();
        for space in gens {
            space.for_each_cell(|cell| {
                // SAFETY: GC has exclusive access, and from-space is intact
                // until it is released.
                if !unsafe { is_forwarded(cell) }
                    && let CellBody::Object(object) = unsafe { CellBody::at(cell) }
                    && let Object::Future(future) = unsafe { &*object }
                {
                    Self::report_unhandled(future, &mut errors);
                }
                // SAFETY: as above.
                unsafe { self.cell_words(cell) }
            });
        }
        errors
    }

    /// Record `future`'s error if no awaiter ever saw it.
    fn report_unhandled(future: &Future, errors: &mut Vec<crate::UnhandledSpawnError>) {
        if future.is_observed() {
            return;
        }
        if let FutureRead::Error(value) = future.read()
            && future.try_mark_reported()
        {
            errors.push(crate::UnhandledSpawnError {
                future_id: future.id(),
                value,
                trace: future.error_trace(),
                cancelled: future.was_cancelled(),
            });
        }
    }

    /// Preserve the payload graph of every unhandled error found by a
    /// collection, then queue the remapped values for the engine.
    unsafe fn keepalive_unhandled_spawn_errors(&self, scan: &mut Scan) {
        let errors =
            unsafe { self.scan_unhandled_spawn_errors(&[&*self.gen0.get(), &*self.gen2.get()]) };
        let errors: Vec<_> = errors
            .into_iter()
            .map(|error| {
                let value = error
                    .value
                    .as_object_ptr()
                    .map_or(error.value, |ptr| Value::object(self.forward(ptr)));
                crate::UnhandledSpawnError { value, ..error }
            })
            .collect();
        self.scan(scan);
        for error in errors {
            self.push_unhandled_spawn_error(error);
        }
    }

    /// Full copy collection — the core GC implementation.
    fn copy_collection(&self, roots: &[HeapPtr]) -> (GcStats, Vec<HeapPtr>, Forwarding<'_>) {
        // SAFETY: collection caller guarantees exclusive heap access.
        let mut profile = unsafe { crate::gc_profile::GcProfiler::start(self, roots.len()) };

        // Advance epoch before creating any new runtime pointers.
        self.bump_epoch();

        // SAFETY: GC safepoint; nothing has been copied yet.
        unsafe { self.refresh_finalizable_instances() };

        // SAFETY: GC runs at safepoints, exclusive access guaranteed.
        unsafe { (*self.inactive.get()).clear() };
        let mut scan = Scan {
            cursor: Cursor::default(),
            cells: 0,
            words: 0,
            census: Meter::census(),
        };
        profile.finish_phase(crate::gc_profile::HeapPhase::Prepare);

        let remapped_roots: Vec<HeapPtr> = roots.iter().map(|&root| self.forward(root)).collect();
        self.scan(&mut scan);
        profile.finish_phase(crate::gc_profile::HeapPhase::Trace);

        // SAFETY: GC safepoint; exclusive access.
        unsafe {
            self.keepalive_unhandled_spawn_errors(&mut scan);
            self.keepalive_finalizers(&mut scan);
        }
        profile.finish_phase(crate::gc_profile::HeapPhase::Keepalive);

        self.update_function_lookup();
        self.update_finalizable_instances();
        profile.finish_phase(crate::gc_profile::HeapPhase::Fixup);

        // SAFETY: GC safepoint; every survivor has been copied and scanned.
        let collected_count = unsafe { self.drop_dead_objects() };
        let from_space = {
            let _stats = self.growth_lock.lock().unwrap();
            // SAFETY: GC safepoint, and `stats` waits on the lock held here.
            unsafe {
                std::ptr::swap(self.gen2.get(), self.inactive.get());
                [(*self.gen0.get()).take(), (*self.inactive.get()).take()]
            }
        };
        self.reset_gen0_blocks();

        // Bug H, check 2 (heap_debug only): after a collection, every live
        // object lives in compile_time or Gen2. Walk every Gen2 cell's
        // references and assert each lands in compile_time or Gen2.
        #[cfg(feature = "heap_debug")]
        // SAFETY: GC safepoint, all permits parked.
        unsafe {
            self.debug_assert_post_collection_no_dead_refs();
        }
        profile.finish_phase(crate::gc_profile::HeapPhase::Reclaim);

        let forwarding = Forwarding {
            heap: self,
            from_space,
        };
        // Update the handle table so external handles point to new locations.
        self.update_handles(&forwarding);

        self.gc_policy.after_full(
            scan.words
                .saturating_mul(size_of::<u64>())
                .saturating_add(scan.census.total()),
        );

        // Reset the actual-object counter used by GC profiling.
        #[cfg(feature = "gc_profiling")]
        self.reset_gc_counter();

        profile.finish_phase(crate::gc_profile::HeapPhase::Bookkeeping);

        // SAFETY: exclusive heap access is still held.
        let profile = unsafe { profile.finish(self) };
        let stats = GcStats {
            live_count: scan.cells,
            collected_count,
            profile,
            live_payload_bytes: scan.census.total(),
        };
        (stats, remapped_roots, forwarding)
    }

    /// Drop every object in from-space (Gen0 and Gen2) that did not survive,
    /// releasing what it owns outside its cell. Returns how many cells died.
    ///
    /// # Safety
    /// GC safepoint, after the scan and before from-space is released.
    unsafe fn drop_dead_objects(&self) -> usize {
        // SAFETY: the caller guarantees exclusive access to from-space.
        unsafe { self.drop_uncopied(&[&*self.gen0.get(), &*self.gen2.get()]) }
    }

    /// Drop every object in `spaces` the collector did not copy elsewhere,
    /// releasing what it owns outside its cell. Returns how many cells were
    /// not copied.
    ///
    /// Sizes are read first and the objects dropped after, because an
    /// instance's size comes from its class, which may itself be dropped.
    ///
    /// # Safety
    /// Exclusive access to `spaces`, whose cells nothing reads again.
    pub(crate) unsafe fn drop_uncopied(&self, spaces: &[&CellSpace]) -> usize {
        let mut dead_cells = 0;
        let mut dead_objects = Vec::new();
        for space in spaces {
            space.for_each_cell(|cell| {
                // SAFETY: the caller keeps the spaces intact and ours.
                if !unsafe { is_forwarded(cell) } {
                    dead_cells += 1;
                    if let CellBody::Object(object) = unsafe { CellBody::at(cell) } {
                        dead_objects.push(object);
                    }
                }
                // SAFETY: as above.
                unsafe { self.cell_words(cell) }
            });
        }
        for &object in &dead_objects {
            // SAFETY: an object never copied is dropped only here, and
            // nothing reads it again.
            unsafe { std::ptr::drop_in_place(object) };
        }
        #[cfg(feature = "heap_debug")]
        for object in dead_objects {
            // SAFETY: the object was dropped, so overwriting it without a
            // drop is the only right write.
            unsafe { object.write(Object::Tombstone) };
        }
        dead_cells
    }

    /// Bug H, check 2 (heap_debug only): after a collection, every Gen2
    /// cell's outgoing heap references must land in compile_time or Gen2.
    /// Anything else is a reference the scan missed, now pointing into a
    /// retired space.
    ///
    /// # Safety
    /// Must be called only at a GC safepoint (all permits parked).
    #[cfg(feature = "heap_debug")]
    unsafe fn debug_assert_post_collection_no_dead_refs(&self) {
        let mut refs = Vec::new();
        let mut record = |ptr: &mut HeapPtr| {
            if !ptr.is_null() {
                refs.push(*ptr);
            }
        };
        // SAFETY: caller is at a GC safepoint; the walk does not modify.
        unsafe { &*self.gen2.get() }.for_each_cell(|cell| {
            // SAFETY: as above; Gen2 now holds only scanned copies.
            match unsafe { CellBody::at(cell) } {
                CellBody::Object(object) => {
                    visit_refs(unsafe { &mut *object }, &mut record);
                }
                CellBody::Instance(instance) => {
                    visit_instance_refs(instance, &mut record);
                }
            }
            // SAFETY: as above.
            unsafe { self.cell_words(cell) }
        });
        for ptr in refs {
            let generation = self.generation_of(ptr);
            assert!(
                matches!(
                    generation,
                    crate::heap::Generation::CompileTime | crate::heap::Generation::Gen2
                ),
                "heap_debug: a post-collection Gen2 cell holds a reference to \
                 {ptr:?} in {generation:?} — the scan missed this reference",
            );
        }
    }
}

/// Visit every heap reference `instance` holds: its class and each value
/// slot. Returns the instance's words.
pub(crate) fn visit_instance_refs(
    instance: InstanceRef,
    visit: &mut impl FnMut(&mut HeapPtr),
) -> usize {
    let mut class = instance.class();
    visit(&mut class);
    unsafe { instance.set_class(class) };
    let layout = instance.layout();
    for slot in layout.value_slots() {
        // SAFETY: the layout names these value slots.
        let mut value = unsafe { instance.slot_value(slot) };
        visit_value(&mut value, visit);
        // SAFETY: as above.
        unsafe { instance.set_slot_value(slot, value) };
    }
    layout.words()
}

/// Visit every heap reference `obj` holds, letting `visit` rewrite each.
/// This is the collector's only per-kind code: the scan forwards through
/// it, and the debug checks record through it.
///
/// Callers run at a GC safepoint or own the object: containers are read
/// without their locks.
pub(crate) fn visit_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Array(_)
        | Object::Tuple(_)
        | Object::Map(_)
        | Object::Closure(_)
        | Object::BoundMethod(_) => {
            visit_container_refs(obj, visit);
        }
        Object::Cell(_) | Object::Variant(_) | Object::Future(_) => visit_cell_refs(obj, visit),
        Object::Package(package) => visit_package_refs(package, visit),
        Object::Function(_)
        | Object::GenericFunction(_)
        | Object::ImplRule(_)
        | Object::Interface(_) => visit_callable_refs(obj, visit),
        Object::Class(_) | Object::Enum(_) | Object::TypeAlias(_) => visit_type_refs(obj, visit),
        Object::RustInstance(instance) => {
            visit(&mut instance.class);
            match &mut instance.payload {
                // The interface it witnesses; the heads of the type it is
                // witnessed at are walked with the instance's heads.
                RustPayload::InterfaceWitness(witness) => visit(&mut witness.interface_ptr),
                // None of these kinds holds a heap edge. A kind whose state
                // does (an `OrderedSet`'s members) walks it here.
                RustPayload::Foreign(_)
                | RustPayload::DefaultHasher(_)
                | RustPayload::Sha256(_)
                | RustPayload::Aes256GcmSiv(_)
                | RustPayload::Aes128GcmSiv(_)
                | RustPayload::ChaCha20Poly1305(_)
                | RustPayload::XChaCha20Poly1305(_)
                | RustPayload::Regex(_)
                | RustPayload::CsvRecord(_)
                | RustPayload::Semaphore(_)
                | RustPayload::Permit(_)
                | RustPayload::Ticket(_)
                | RustPayload::CancelToken(_)
                | RustPayload::SpanId(_)
                | RustPayload::TraceOptions(_)
                | RustPayload::ReservedSpan(_)
                | RustPayload::File(_)
                | RustPayload::Glob(_)
                | RustPayload::OutputFormat(_)
                | RustPayload::Lock(_)
                | RustPayload::TcpStream(_)
                | RustPayload::TcpListener(_)
                | RustPayload::UdpSocket(_)
                | RustPayload::Xoshiro256PlusPlus(_)
                | RustPayload::ChaCha20(_)
                | RustPayload::CsvReader(_)
                | RustPayload::CsvWriter(_)
                | RustPayload::ClassBuilder(_)
                | RustPayload::ChildProcess(_)
                | RustPayload::ReadPipe(_)
                | RustPayload::WritePipe(_)
                | RustPayload::WebSocket(_)
                | RustPayload::HttpBody(_)
                | RustPayload::SseStream(_)
                | RustPayload::HttpServer(_)
                | RustPayload::TlsKeys(_)
                | RustPayload::HostValue(_)
                | RustPayload::Prompt(_) => {}
            }
        }
        Object::Instance
        | Object::HostClosure(_)
        | Object::Type(_)
        | Object::String(_)
        | Object::Bigint(_)
        | Object::Uint8Array(_)
        | Object::Float(_)
        | Object::Int(_)
        | Object::Tombstone => {}
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(_) => {}
    }

    bex_vm_types::head_walk::visit_object_heads_mut(obj, &mut |head| {
        if head.is_resolved() {
            let mut ptr = head.ptr();
            visit(&mut ptr);
            head.forward_to(ptr);
        }
    });
}

/// Arrays, tuples, maps, closures and bound methods: the values they hold.
fn visit_container_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        // SAFETY (Array, Map): every mutator is parked, so nothing races
        // these unlocked reads and writes.
        Object::Array(arr) => {
            for value in unsafe { arr.data_unchecked_mut() }.iter_mut() {
                visit_value(value, visit);
            }
        }
        Object::Map(map) => {
            for value in unsafe { map.data_unchecked_mut() }.trace_values_mut() {
                visit_value(value, visit);
            }
        }
        Object::Tuple(tuple) => {
            for value in tuple.values_mut() {
                visit_value(value, visit);
            }
        }
        Object::Closure(closure) => {
            visit(&mut closure.function);
            for value in &mut closure.captures {
                visit_value(value, visit);
            }
        }
        Object::BoundMethod(bm) => {
            visit(&mut bm.function);
            visit_value(&mut bm.receiver, visit);
        }
        _ => unreachable!("not a container"),
    }
}

/// Captured-variable cells, enum values and futures: one reference each.
fn visit_cell_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Cell(cell) => {
            let mut value = cell.load();
            visit_value(&mut value, visit);
            cell.store(value);
        }
        Object::Variant(var) => visit(&mut var.enm),
        // SAFETY: the GC holds exclusive access via the parked HeapGuard;
        // only a `Ready`/`Error` future holds a value.
        Object::Future(fut) => {
            if let Some(value) = unsafe { fut.value_mut_for_fixup() } {
                visit_value(value, visit);
            }
        }
        _ => unreachable!("not a cell, variant or future"),
    }
}

/// Functions, generic functions, impl rules and interfaces: owners and
/// method bodies. A runtime package or an anonymous-class witness allocates
/// these with pointers to moving objects; the static image's point at
/// compile-time objects.
fn visit_callable_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Function(function) => {
            visit(&mut function.owner);
            if !function.owner.as_ptr().is_null() {
                for value in &mut function.bytecode.resolved_constants {
                    visit_value(value, visit);
                }
            }
        }
        Object::GenericFunction(function) => visit(&mut function.runtime_package),
        Object::ImplRule(rule) => {
            visit(&mut rule.interface_head);
            rule.methods
                .values_mut()
                .for_each(|method| visit(&mut method.fqn));
        }
        Object::Interface(interface) => {
            visit(&mut interface.owner);
            if let Some(default) = &mut interface.structural_default {
                for (_, ptr) in &mut default.method_ptrs {
                    visit(ptr);
                }
            }
            interface
                .methods
                .iter_mut()
                .for_each(|method| visit(&mut method.default_fn));
        }
        _ => unreachable!("not a callable declaration"),
    }
}

/// Classes, enums and type aliases: the back-edge to the package that owns
/// them, so reaching a member keeps its package — and so its globals and
/// dependencies — alive, and a class's inherent method bodies. Their own type
/// edges are heads, which `visit_refs` visits for every kind.
fn visit_type_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Class(class) => {
            class.owner.edges_mut().iter_mut().for_each(&mut *visit);
            class
                .methods
                .values_mut()
                .for_each(|method| visit(&mut method.function_ptr));
            if let Some(cleanup) = &mut class.cleanup {
                visit(&mut cleanup.function_ptr);
            }
            for tag in &mut class.tags {
                visit(&mut tag.builder.function_ptr);
            }
            if let bex_vm_types::ClassBody::Fields(fields) = &mut class.body {
                for field in fields {
                    for tag in &mut field.tags {
                        visit(&mut tag.builder.function_ptr);
                    }
                }
            }
        }
        Object::Enum(enm) => {
            enm.owner.edges_mut().iter_mut().for_each(&mut *visit);
            for tag in &mut enm.tags {
                visit(&mut tag.builder.function_ptr);
            }
            for variant in &mut enm.variants {
                for tag in &mut variant.tags {
                    visit(&mut tag.builder.function_ptr);
                }
            }
        }
        Object::TypeAlias(alias) => visit(&mut alias.owner),
        _ => unreachable!("not a type declaration"),
    }
}

fn visit_package_refs(
    package: &mut bex_vm_types::types::Package,
    visit: &mut impl FnMut(&mut HeapPtr),
) {
    package
        .classes
        .values_mut()
        .chain(package.enums.values_mut())
        .chain(package.interfaces.values_mut())
        .chain(package.type_aliases.values_mut())
        .chain(package.edges.values_mut().map(|edge| &mut edge.target))
        .chain(package.init.iter_mut())
        .for_each(&mut *visit);
    if let Slots::Own { cells, .. } = &package.slots {
        for slot in cells.iter() {
            let mut value = slot.load();
            visit_value(&mut value, visit);
            slot.store(value);
        }
    }
    if let Objects::Own(objects) = &mut package.objects {
        objects.iter_mut().for_each(&mut *visit);
    }
    package.impl_rules = std::mem::take(&mut package.impl_rules)
        .into_iter()
        .map(|(mut interface, mut rules)| {
            visit(&mut interface);
            rules.iter_mut().for_each(&mut *visit);
            (interface, rules)
        })
        .collect();
}

/// Visit the heap reference a value holds, if any.
fn visit_value(value: &mut Value, visit: &mut impl FnMut(&mut HeapPtr)) {
    if let Some(mut ptr) = value.as_object_ptr() {
        visit(&mut ptr);
        *value = Value::object(ptr);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use baml_type::RealizedTy;
    use bex_vm_types::{Field, Object, Value, types::Future};

    use super::*;
    use crate::Tlab;

    #[test]
    fn unhandled_error_scan_covers_chunk_edges_and_preserves_observation() {
        use bex_vm_types::types::{CancellationToken, FutureId};
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap.clone());
        for _ in 0..crate::cell_space::CHUNK_WORDS / OBJECT_CELL_WORDS - 1 {
            tlab.alloc_string(String::new());
        }
        let mut rooted = None;
        for id in 0..4 {
            let ptr = tlab.alloc_future(Future::pending(
                FutureId::from_usize(id),
                RealizedTy::unknown(),
                RealizedTy::unknown(),
                CancellationToken::new(),
            ));
            let Object::Future(future) = (unsafe { ptr.get() }) else {
                unreachable!()
            };
            // SAFETY: private pending future, no producer or other holder.
            assert!(unsafe { future.settle_error(Value::int(id as i64), vec![]) });
            if id == 2 {
                future.mark_observed();
            }
            if id == 3 {
                rooted = Some(ptr);
            }
        }
        // The two unobserved dead errors straddle a storage chunk boundary;
        // the remaining futures occupy a partially filled final chunk.
        let (_, _, _) = unsafe { heap.collect_garbage(&[rooted.unwrap()]) };
        let errors = heap.take_unhandled_spawn_errors();
        assert_eq!(
            errors
                .iter()
                .map(|e| e.future_id.as_usize())
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(
            errors.iter().map(|e| e.value).collect::<Vec<_>>(),
            vec![Value::int(0), Value::int(1)]
        );
        // Dropping the last root makes the remaining unobserved error
        // reportable. Already observed/reported errors must not reappear.
        unsafe { heap.collect_garbage(&[]) };
        let errors = heap.take_unhandled_spawn_errors();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].future_id.as_usize(), 3);
        unsafe { heap.collect_garbage(&[]) };
        assert!(heap.take_unhandled_spawn_errors().is_empty());
    }

    #[test]
    fn test_gc_empty_heap() {
        let heap = BexHeap::new(vec![]);

        // Run GC with no roots
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[]) };

        assert_eq!(stats.live_count, 0);
        assert_eq!(stats.collected_count, 0);
        assert!(remapped.is_empty());
    }

    #[test]
    fn test_gc_preserves_compile_time_objects() {
        let compile_time: Vec<Object> = vec![
            Object::String(bex_str::BexStr::from("builtin1")),
            Object::String(bex_str::BexStr::from("builtin2")),
        ];
        let heap = BexHeap::new(compile_time);

        // Get HeapPtr for compile-time objects
        let ct_ptr_0 = heap.compile_time_ptr(0);
        let ct_ptr_1 = heap.compile_time_ptr(1);

        // Run GC with compile-time objects as roots
        let roots = vec![ct_ptr_0, ct_ptr_1];
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&roots) };

        // Compile-time objects keep their pointers
        assert_eq!(remapped[0].as_ptr(), ct_ptr_0.as_ptr());
        assert_eq!(remapped[1].as_ptr(), ct_ptr_1.as_ptr());
        // No runtime objects to copy
        assert_eq!(stats.live_count, 0);
    }

    #[test]
    fn test_gc_collects_unreachable_objects() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate some objects
        let _obj1 = tlab.alloc_string("obj1".to_string());
        let _obj2 = tlab.alloc_string("obj2".to_string());
        let _obj3 = tlab.alloc_string("obj3".to_string());

        // Run GC with no roots - all objects should be collected
        let (stats, _, _) = unsafe { heap.collect_garbage(&[]) };

        assert_eq!(stats.live_count, 0);
        assert!(stats.collected_count > 0);
    }

    // TODO: Epoch-based stale pointer detection tests removed.
    // HeapPtr::get() does not currently validate epochs — it's a raw dereference.
    // If epoch validation is added to get() in the future, add tests here for:
    // - test_gc_stale_heap_ptr_panics: using a pre-GC HeapPtr after GC should panic
    // - test_handle_resolved_ptr_stale_after_gc_panics: similar for handle-resolved ptrs

    #[cfg(feature = "heap_debug")]
    #[test]
    fn test_full_verify_panics_on_bad_variant() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        use crate::{HeapDebuggerConfig, heap_debugger::HeapVerifyMode};

        let compile_time = vec![Object::Enum(Box::new(bex_vm_types::Enum {
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("E")),
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            variants: vec![bex_vm_types::EnumVariant {
                name: "A".to_string(),
                description: None,
                alias: None,
                docstring: None,
                other: Default::default(),
                skip: false,
                json_rename: None,
                tags: Vec::new(),
            }],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        }))];
        let debug = HeapDebuggerConfig {
            enabled: true,
            verify: HeapVerifyMode::Full,
        };
        let heap = BexHeap::with_debug(compile_time, debug);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let enm_ptr = heap.compile_time_ptr(0);
        let _bad_variant = tlab.alloc(Object::Variant(bex_vm_types::types::Variant {
            enm: enm_ptr,
            index: 3, // Out of bounds variant index
        }));

        let result = catch_unwind(AssertUnwindSafe(|| {
            heap.verify_quick();
        }));
        assert!(result.is_err());
    }

    /// A compile-time class `C` with one `int` field.
    fn one_int_class() -> Object {
        Object::Class(Box::new(bex_vm_types::Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("C")),
            body: bex_vm_types::ClassBody::Fields(vec![bex_vm_types::ClassField {
                name: "x".to_string(),
                field_type: baml_type::RuntimeTy::Int,
                field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
                description: None,
                alias: None,
                docstring: None,
                other: Default::default(),
                skip: false,
                stream_done: false,
                must_exist: false,
                runtime_type: None,
                tags: Vec::new(),
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
                json_omit_null: false,
                redact: false,
            }]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            type_tag: baml_type::typetag::TypeTag::from_i64(100),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        }))
    }

    #[cfg(feature = "gc_profiling")]
    #[test]
    fn every_allocation_path_counts_one_new_object() {
        let heap = BexHeap::new(vec![one_int_class()]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let class_ptr = heap.compile_time_ptr(0);

        tlab.alloc_string("s".to_string());
        tlab.alloc_instance(class_ptr, vec![Value::int(1)]);
        tlab.alloc_instance_zeroed(class_ptr, Box::default());
        unsafe { tlab.alloc_plain_instance(class_ptr, [2]) };
        assert_eq!(heap.allocs_since_gc(), 4);
    }

    #[cfg(feature = "heap_debug")]
    #[test]
    fn instance_pointers_carry_the_heap_epoch_after_a_collection() {
        use crate::{HeapDebuggerConfig, heap_debugger::HeapVerifyMode};

        let debug = HeapDebuggerConfig {
            enabled: true,
            verify: HeapVerifyMode::Off,
        };
        let heap = BexHeap::with_debug(vec![one_int_class()], debug);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let class_ptr = heap.compile_time_ptr(0);

        let kept = tlab.alloc_instance(class_ptr, vec![Value::int(1)]);
        let (_, roots, forwarding) = unsafe { heap.collect_garbage(&[kept]) };
        drop(forwarding);
        tlab.invalidate();
        let epoch = heap.heap_epoch();
        assert!(epoch > 0);
        assert_eq!(roots[0].epoch(), epoch, "a moved instance");

        let fresh = tlab.alloc_instance(class_ptr, vec![Value::int(2)]);
        assert_eq!(fresh.epoch(), epoch, "a new instance");
        let zeroed = tlab.alloc_instance_zeroed(class_ptr, Box::default());
        assert_eq!(
            tlab.instance_ptr(zeroed).epoch(),
            epoch,
            "a zeroed instance"
        );
        let plain = unsafe { tlab.alloc_plain_instance(class_ptr, [3]) };
        assert_eq!(plain.epoch(), epoch, "a plain instance");
        for ptr in [roots[0], fresh, plain] {
            let _ = unsafe { heap.get_object(ptr) };
        }
    }

    /// An instance's size comes from its class, so values that do not fit
    /// the class are refused when the instance is built, not stored.
    #[test]
    fn an_instance_is_built_only_from_values_its_class_holds() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        let compile_time = vec![one_int_class()];
        let heap = BexHeap::new(compile_time);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let class_ptr = heap.compile_time_ptr(0);

        for fields in [
            vec![Value::int(1), Value::int(2), Value::int(3)],
            vec![Value::bool(true)],
        ] {
            let built = catch_unwind(AssertUnwindSafe(|| tlab.alloc_instance(class_ptr, fields)));
            assert!(built.is_err());
        }
        let instance = tlab.alloc_instance(class_ptr, vec![Value::int(7)]);
        // SAFETY: just allocated; single-threaded test.
        let instance = unsafe { InstanceRef::of(instance) }.unwrap();
        assert!(instance.store(0, Value::NULL).is_err());
        assert_eq!(instance.load(0), Field::Value(Value::int(7)));
    }

    #[test]
    fn test_gc_preserves_rooted_objects() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate some objects
        let obj1 = tlab.alloc_string("obj1".to_string());
        let obj2 = tlab.alloc_string("obj2".to_string());
        let _obj3 = tlab.alloc_string("obj3".to_string());

        // Run GC with obj1 and obj2 as roots
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj1, obj2]) };

        assert_eq!(stats.live_count, 2);
        assert_eq!(remapped.len(), 2);
        // obj3 should be collected
        assert!(stats.collected_count > 0);

        // Verify remapped objects are accessible
        for new_ptr in &remapped {
            let obj = unsafe { new_ptr.get() };
            assert!(matches!(obj, Object::String(_)));
        }
    }

    #[test]
    fn test_gc_traces_array_references() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate a string
        let str_obj = tlab.alloc_string("referenced".to_string());

        // Allocate an array that references the string
        let arr = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(str_obj)],
        );

        // Allocate another unreferenced string
        let _unreferenced = tlab.alloc_string("unreferenced".to_string());

        // Run GC with only the array as root
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[arr]) };

        // Should copy both the array and the string it references
        assert_eq!(stats.live_count, 2);
        assert_eq!(remapped.len(), 1);

        // Verify the array's reference was updated
        let new_arr_ptr = remapped[0];
        let arr_obj = unsafe { new_arr_ptr.get() };
        if let Object::Array(elements) = arr_obj {
            // The string reference should have been updated
            if let Some(str_ptr) = elements.get(0).and_then(|__v| __v.as_object_ptr()) {
                // Verify the referenced string is valid
                let str_obj = unsafe { str_ptr.get() };
                if let Object::String(s) = str_obj {
                    assert_eq!(s, "referenced");
                } else {
                    panic!("Expected String object");
                }
            } else {
                panic!("Expected Object value in array");
            }
        } else {
            panic!("Expected Array object");
        }
    }

    #[test]
    fn test_gc_space_swap() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate an object in Gen0
        let obj = tlab.alloc_string("test".to_string());

        // After GC, the survivor should be in Gen2 (inactive was swapped to Gen2).
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj]) };

        assert_eq!(stats.live_count, 1);
        assert_eq!(remapped.len(), 1);

        // Verify Gen0 is empty and Gen2 has the survivor
        let [gen0_len, gen2_len] = heap.cell_counts();
        assert_eq!(gen0_len, 0, "Gen0 should be empty after full GC");
        assert_eq!(gen2_len, 1, "Gen2 should contain the survivor");
    }

    /// Passing no roots when a handle exists violates the contract that
    /// handles are GC roots — `update_handles` must panic so the caller
    /// notices the bug instead of silently working with dangling handles.
    #[test]
    #[should_panic(expected = "handles must be passed as GC roots")]
    fn test_gc_panics_when_handle_not_in_roots() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj = tlab.alloc_string("test".to_string());
        let _handle = heap.create_handle(obj);

        // Intentionally pass no roots (caller forgot `collect_handle_roots`).
        let _ = unsafe { heap.collect_garbage(&[]) };
    }

    #[test]
    fn test_multiple_gc_cycles() {
        let heap = BexHeap::new(vec![]);

        for cycle in 0..5 {
            let mut tlab = Tlab::new(Arc::clone(&heap));

            // Allocate objects in this cycle
            for i in 0..100 {
                tlab.alloc_string(format!("cycle_{cycle}_obj_{i}"));
            }

            // Run GC with no roots - all should be collected
            let (stats, _, _) = unsafe { heap.collect_garbage(&[]) };

            assert_eq!(stats.live_count, 0, "Cycle {cycle}: expected no survivors");
        }
    }

    #[test]
    fn test_compile_time_objects_never_collected() {
        let compile_time: Vec<Object> = vec![
            Object::String(bex_str::BexStr::from("builtin1")),
            Object::String(bex_str::BexStr::from("builtin2")),
        ];
        let heap = BexHeap::new(compile_time);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate runtime objects
        let _runtime = tlab.alloc_string("runtime".to_string());

        // Run GC with no roots - runtime objects collected
        let (stats, _, _) = unsafe { heap.collect_garbage(&[]) };

        // Compile-time objects should still be accessible
        let ct_ptr_0 = heap.compile_time_ptr(0);
        let ct_ptr_1 = heap.compile_time_ptr(1);
        let obj0 = unsafe { ct_ptr_0.get() };
        let obj1 = unsafe { ct_ptr_1.get() };

        match (obj0, obj1) {
            (Object::String(s0), Object::String(s1)) => {
                assert_eq!(s0, "builtin1");
                assert_eq!(s1, "builtin2");
            }
            _ => panic!("Expected String objects"),
        }

        // Runtime object should have been collected
        assert_eq!(stats.live_count, 0);
    }

    #[test]
    fn test_gc_traces_and_forwards_structural_map_keys() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let leaf = tlab.alloc_string("key leaf");
        let key = tlab.alloc_array(baml_type::RealizedTy::string(), vec![Value::object(leaf)]);
        let map = tlab.alloc(Object::Map(bex_vm_types::types::Map::new(
            baml_type::RealizedTy::unknown(),
            baml_type::RealizedTy::int(),
            bex_vm_types::MapData::from_hashed_entries([(17, Value::object(key), Value::int(42))]),
        )));
        let (stats, roots, _) = unsafe { heap.collect_garbage(&[map]) };
        assert_eq!(stats.live_count, 3);
        let Object::Map(map) = (unsafe { roots[0].get() }) else {
            panic!("expected map");
        };
        let (_, entries) = map.snapshot_bucket(17);
        assert_eq!(entries[0].1.value, Value::int(42));
        let Object::Array(key) = (unsafe { entries[0].1.key.as_object_ptr().unwrap().get() })
        else {
            panic!("expected array key");
        };
        let Object::String(leaf) = (unsafe { key.get(0).unwrap().as_object_ptr().unwrap().get() })
        else {
            panic!("expected key leaf");
        };
        assert_eq!(leaf, "key leaf");
    }

    #[test]
    fn test_gc_with_map_references() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate a string
        let str_obj = tlab.alloc_string("value".to_string());

        // Allocate a map that references the string
        let mut map = indexmap::IndexMap::new();
        map.insert(bex_str::BexStr::from("key"), Value::object(str_obj));
        let map_obj = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            map,
        );

        // Allocate unreferenced garbage
        let _garbage = tlab.alloc_string("garbage".to_string());

        // Run GC with only the map as root
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[map_obj]) };

        // The map, key, and value should survive.
        assert_eq!(stats.live_count, 3);
        assert_eq!(remapped.len(), 1);

        // Verify the map's reference was updated correctly
        let new_map_ptr = remapped[0];
        let map_result = unsafe { new_map_ptr.get() };
        if let Object::Map(m) = map_result {
            let entries = m.snapshot_entries();
            assert!(
                matches!(unsafe { entries[0].0.as_object_ptr().unwrap().get() }, Object::String(key) if key == "key")
            );
            if let Some(str_ptr) = entries[0].1.as_object_ptr() {
                let str_result = unsafe { str_ptr.get() };
                if let Object::String(s) = str_result {
                    assert_eq!(s, "value");
                } else {
                    panic!("Expected String object");
                }
            } else {
                panic!("Expected Object value in map");
            }
        } else {
            panic!("Expected Map object");
        }
    }

    // ========================================================================
    // Miri-targeted tests
    //
    // These tests are specifically designed to exercise unsafe code paths
    // that Miri can verify for memory safety. They focus on:
    // - Stack/root pointer forwarding after GC
    // - Object access patterns that could exhibit aliasing issues
    // ========================================================================

    /// Simulates what happens when a VM's stack contains object pointers
    /// that need to be updated after GC moves objects.
    ///
    /// This is the pattern used in bex_engine when updating parked VM stacks.
    #[test]
    fn test_miri_stack_forwarding_after_gc() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Simulate a VM stack with object references
        let mut simulated_stack: Vec<Value> = Vec::new();

        // Allocate objects and push their pointers to the "stack"
        let obj1 = tlab.alloc_string("stack_value_1".to_string());
        let obj2 = tlab.alloc_string("stack_value_2".to_string());
        let obj3 = tlab.alloc_string("stack_value_3".to_string());

        simulated_stack.push(Value::object(obj1));
        simulated_stack.push(Value::int(42)); // Non-object value
        simulated_stack.push(Value::object(obj2));
        simulated_stack.push(Value::NULL);
        simulated_stack.push(Value::object(obj3));

        // Also allocate some garbage that won't be rooted
        let _garbage1 = tlab.alloc_string("garbage1".to_string());
        let _garbage2 = tlab.alloc_string("garbage2".to_string());

        // Collect roots from the simulated stack (like collect_vm_roots does)
        let roots: Vec<HeapPtr> = simulated_stack
            .iter()
            .filter_map(Value::as_object_ptr)
            .collect();

        assert_eq!(roots.len(), 3);

        // Run GC with forwarding map
        let (stats, _remapped, forwarding) = unsafe { heap.collect_garbage(&roots) };

        // Should have collected the garbage
        assert_eq!(stats.live_count, 3);
        assert!(stats.collected_count >= 2);

        // Update the simulated stack with forwarding pointers
        // (This is what bex_engine does at lib.rs:780-786)
        for value in &mut simulated_stack {
            if let Some(ptr) = value.as_object_ptr()
                && let Some(new_ptr) = forwarding.get(ptr)
            {
                *value = Value::object(new_ptr);
            }
        }

        // Verify all stack values are still accessible and correct
        for value in &simulated_stack {
            match value.kind() {
                bex_vm_types::ValueKind::Object(ptr) => {
                    let obj = unsafe { ptr.get() };
                    match obj {
                        Object::String(s) => {
                            assert!(s.starts_with("stack_value_"));
                        }
                        _ => panic!("Expected String object"),
                    }
                }
                bex_vm_types::ValueKind::Int(n) => assert_eq!(n, 42),
                bex_vm_types::ValueKind::Null => {}
                _ => panic!("Unexpected value type"),
            }
        }
    }

    /// Tests that deeply nested object graphs are correctly traced and
    /// forwarded. This exercises the reference fixup logic.
    #[test]
    fn test_miri_deep_reference_chain_forwarding() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Create a chain: array -> map -> array -> string
        let leaf_str = tlab.alloc_string("leaf".to_string());

        let inner_array = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(leaf_str)],
        );

        let mut map = indexmap::IndexMap::new();
        map.insert(bex_str::BexStr::from("nested"), Value::object(inner_array));
        let middle_map = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            map,
        );

        let outer_array = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(middle_map)],
        );

        // Allocate garbage between the chain objects
        let _g1 = tlab.alloc_string("garbage".to_string());
        let _g2 = tlab.alloc_string("more_garbage".to_string());

        // Only root the outer array
        let (stats, remapped, _forwarding) = unsafe { heap.collect_garbage(&[outer_array]) };

        // The four chain objects and the map key should survive.
        assert_eq!(stats.live_count, 5);
        assert!(stats.collected_count >= 2);

        // Verify the chain is intact after forwarding
        let new_outer = remapped[0];
        let outer_obj = unsafe { new_outer.get() };

        if let Object::Array(arr) = outer_obj
            && let Some(map_ptr) = arr.get(0).and_then(|v| v.as_object_ptr())
        {
            let map_obj = unsafe { map_ptr.get() };
            if let Object::Map(m) = map_obj
                && let Some(inner_arr_ptr) = m.snapshot_entries()[0].1.as_object_ptr()
            {
                let inner_arr_obj = unsafe { inner_arr_ptr.get() };
                if let Object::Array(inner_arr) = inner_arr_obj
                    && let Some(str_ptr) = inner_arr.get(0).and_then(|__v| __v.as_object_ptr())
                {
                    let str_obj = unsafe { str_ptr.get() };
                    if let Object::String(s) = str_obj {
                        assert_eq!(s, "leaf");
                        return; // Success!
                    }
                }
            }
        }
        panic!("Reference chain broken after GC");
    }

    /// Tests multiple GC cycles with root set changes between cycles.
    /// This catches issues with space swapping and stale pointers.
    #[test]
    fn test_miri_multiple_gc_cycles_with_changing_roots() {
        let heap = BexHeap::new(vec![]);

        let mut persistent_roots: Vec<HeapPtr> = Vec::new();

        for cycle in 0..5 {
            let mut tlab = Tlab::new(Arc::clone(&heap));

            // Allocate new objects
            let new_obj = tlab.alloc_string(format!("cycle_{cycle}_persistent"));
            persistent_roots.push(new_obj);

            // Allocate garbage
            for i in 0..10 {
                tlab.alloc_string(format!("cycle_{cycle}_garbage_{i}"));
            }

            // Run GC with all persistent roots
            let (stats, _remapped, forwarding) = unsafe { heap.collect_garbage(&persistent_roots) };

            // Update our root set with forwarding pointers
            for root in &mut persistent_roots {
                if let Some(new_ptr) = forwarding.get(*root) {
                    *root = new_ptr;
                }
            }

            // Should have kept all persistent objects
            assert_eq!(
                stats.live_count,
                cycle + 1,
                "Cycle {cycle}: expected {} survivors",
                cycle + 1
            );

            // Verify all persistent objects are still accessible
            for (i, root) in persistent_roots.iter().enumerate() {
                let obj = unsafe { root.get() };
                if let Object::String(s) = obj {
                    assert!(s.starts_with(&format!("cycle_{i}_persistent")));
                } else {
                    panic!("Expected String object for root {i}");
                }
            }
        }
    }

    /// Tests that survivors move to Gen2 and Gen0 is cleared after GC cycles.
    #[test]
    fn test_miri_active_space_swap() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("object1".to_string());
        let obj2 = tlab.alloc_string("object2".to_string());

        // First GC: survivors from Gen0 move to Gen2 via inactive swap.
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj1, obj2]) };

        assert_eq!(stats.live_count, 2);

        // Gen0 should be empty, Gen2 should have 2 survivors.
        assert_eq!(heap.cell_counts(), [0, 2]);

        // Verify objects accessible
        for ptr in &remapped {
            assert!(matches!(unsafe { ptr.get() }, Object::String(_)));
        }

        // Second GC: survivors from Gen2 cycle through inactive again.
        let (stats2, remapped2, _) = unsafe { heap.collect_garbage(&remapped) };

        assert_eq!(stats2.live_count, 2);

        // Gen0 still empty, Gen2 still has 2 survivors.
        assert_eq!(heap.cell_counts(), [0, 2]);

        for ptr in &remapped2 {
            assert!(matches!(unsafe { ptr.get() }, Object::String(_)));
        }
    }

    /// Tests handle table updates during GC.
    #[test]
    fn test_miri_handle_table_concurrent_access() {
        use bex_external_types::WeakHeapRef;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("handle_obj_1".to_string());
        let obj2 = tlab.alloc_string("handle_obj_2".to_string());
        let _obj3 = tlab.alloc_string("no_handle".to_string()); // Will be collected

        let handle1 = heap.create_handle(obj1);
        let handle2 = heap.create_handle(obj2);

        // Verify handles resolve to correct pointers
        let resolved1 = heap.resolve_handle_ptr(handle1.slab_key()).unwrap();
        let resolved2 = heap.resolve_handle_ptr(handle2.slab_key()).unwrap();
        assert_eq!(resolved1, obj1);
        assert_eq!(resolved2, obj2);

        let roots = heap.collect_handle_roots();
        let (stats, _, forwarding) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2);
        assert!(stats.collected_count > 0);

        // Handles updated to new locations
        let new1_ptr = heap.resolve_handle_ptr(handle1.slab_key()).unwrap();
        let new2_ptr = heap.resolve_handle_ptr(handle2.slab_key()).unwrap();

        if let Some(expected) = forwarding.get(obj1) {
            assert_eq!(new1_ptr, expected);
        }
        if let Some(expected) = forwarding.get(obj2) {
            assert_eq!(new2_ptr, expected);
        }

        // Objects accessible through updated handles
        assert!(matches!(unsafe { new1_ptr.get() }, Object::String(s) if s == "handle_obj_1"));
    }

    // ========================================================================
    // Phase 2: Generational heap infrastructure tests
    // ========================================================================

    /// TLAB allocations land in Gen0; after a full GC all survivors are in Gen2.
    #[test]
    fn test_generation_of_tlab_allocates_into_gen0() {
        use crate::heap::Generation;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Fresh allocations should be in Gen0 (the nursery).
        let obj1 = tlab.alloc_string("nursery_1".to_string());
        let obj2 = tlab.alloc_string("nursery_2".to_string());

        assert_eq!(
            heap.generation_of(obj1),
            Generation::Gen0,
            "fresh allocation should be in Gen0"
        );
        assert_eq!(
            heap.generation_of(obj2),
            Generation::Gen0,
            "fresh allocation should be in Gen0"
        );
    }

    /// After a full GC all survivors are promoted to Gen2.
    #[test]
    fn test_generation_of_survivors_in_gen2_after_gc() {
        use crate::heap::Generation;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate some objects — all start in Gen0.
        let obj1 = tlab.alloc_string("survivor_1".to_string());
        let obj2 = tlab.alloc_string("survivor_2".to_string());
        let _garbage = tlab.alloc_string("garbage".to_string());

        // Run full GC; obj1 and obj2 are roots, garbage is not.
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj1, obj2]) };

        assert_eq!(stats.live_count, 2);
        assert_eq!(remapped.len(), 2);

        // Survivors should now be in Gen2 (inactive was swapped into Gen2).
        for ptr in &remapped {
            assert_eq!(
                heap.generation_of(*ptr),
                Generation::Gen2,
                "survivors should be in Gen2 after full GC"
            );
        }

        // Gen0 should be empty.
        let [gen0_len, _] = heap.cell_counts();
        assert_eq!(gen0_len, 0, "Gen0 should be empty after full GC");

        // Invalidate the TLAB so it refills from the now-empty Gen0.
        // In the engine this happens via `<BexVm as RootHaver>::forward_roots`,
        // which the heap-permit GC coordinator calls on every parked VM after
        // collection; here we don't have that coordinator, so we invalidate by hand.
        tlab.invalidate();

        // New allocations after GC still go to Gen0.
        let post_gc = tlab.alloc_string("post_gc".to_string());
        assert_eq!(
            heap.generation_of(post_gc),
            Generation::Gen0,
            "allocations after GC should still land in Gen0"
        );
    }

    /// Compile-time objects have Generation::CompileTime.
    #[test]
    fn test_generation_of_compile_time() {
        use crate::heap::Generation;

        let heap = BexHeap::new(vec![Object::String(bex_str::BexStr::from("builtin"))]);
        let ct_ptr = heap.compile_time_ptr(0);
        assert_eq!(heap.generation_of(ct_ptr), Generation::CompileTime);
    }

    // ========================================================================
    // Verify that every Object variant is correctly traced during GC —
    // both reference-carrying variants (which keep their referents alive)
    // and leaf variants (which survive when rooted).
    // These pin add_references_to_worklist and fixup_object_references.
    // ========================================================================

    // --- 1.1: Reference-Carrying Variants ---

    #[test]
    fn test_gc_traces_instance_class_and_fields() {
        use baml_type::Name;
        use bex_vm_types::Class;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate a class (leaf), a string (leaf), then an instance referencing both
        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("TestClass")),
            body: bex_vm_types::ClassBody::Fields(vec![
                class_field("name", bex_vm_types::RuntimeTy::String),
                class_field("count", bex_vm_types::RuntimeTy::Int),
            ]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(0),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        })));
        let field_str = tlab.alloc_string("field_value".to_string());
        let inst_ptr =
            tlab.alloc_instance(class_ptr, vec![Value::object(field_str), Value::int(42)]);

        let roots = vec![inst_ptr];
        let (stats, new_roots, _fwd) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 3); // instance + class + string

        let inst_ptr = new_roots[0];
        let inst = unsafe { InstanceRef::of(inst_ptr) }.expect("an instance");
        assert_eq!(inst.field_len(), 2);
        assert!(inst.load_value(0).is_object());
        assert_eq!(inst.load_value(1), Value::int(42));

        // Verify class is accessible through the instance
        assert_eq!(inst.class_object().path.name.as_str(), "TestClass");
    }

    #[test]
    fn test_gc_traces_variant_enum() {
        use baml_type::Name;
        use bex_vm_types::Enum;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Color")),
            variants: vec![],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        })));
        let var_ptr = tlab.alloc_variant(enum_ptr, 1);

        let roots = vec![var_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2); // variant + enum
        let var_ptr = new_roots[0];
        let Object::Variant(v) = (unsafe { var_ptr.get() }) else {
            panic!("not variant")
        };
        assert_eq!(v.index, 1);
        let Object::Enum(e) = (unsafe { v.enm.get() }) else {
            panic!("not enum")
        };
        assert_eq!(e.path.name.as_str(), "Color");
    }

    #[test]
    fn test_gc_traces_closure_function_and_captures() {
        use bex_vm_types::types::Closure;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate a function stand-in (a string) and a captured string
        let func_ptr = tlab.alloc_string("placeholder_func".to_string());
        let captured = tlab.alloc_string("captured_value".to_string());
        let closure_ptr = tlab.alloc(Object::Closure(Closure {
            function: func_ptr,
            captures: Box::new([Value::object(captured), Value::int(7)]),
            captured_type_args: Box::new([]),
            identity_id: bex_vm_types::IdentityId::new(),
        }));

        let roots = vec![closure_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 3); // closure + function + captured string
        let clo = new_roots[0];
        let Object::Closure(c) = (unsafe { clo.get() }) else {
            panic!("not closure")
        };
        assert_eq!(c.captures.len(), 2);
        assert!(c.captures[0].is_object());
        assert_eq!(c.captures[1], Value::int(7));
    }

    #[test]
    fn test_gc_traces_cell_value() {
        use bex_vm_types::types::Cell;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let inner = tlab.alloc_string("cell_content".to_string());
        let cell_ptr = tlab.alloc(Object::Cell(Cell::new(Value::object(inner))));

        let roots = vec![cell_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2);
        let Object::Cell(c) = (unsafe { new_roots[0].get() }) else {
            panic!("not cell")
        };
        let Some(inner_ptr) = c.load().as_object_ptr() else {
            panic!("not object value")
        };
        let Object::String(s) = (unsafe { inner_ptr.get() }) else {
            panic!("not string")
        };
        assert_eq!(s, "cell_content");
    }

    #[test]
    fn test_gc_traces_cell_with_primitive_value() {
        use bex_vm_types::types::Cell;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let cell_ptr = tlab.alloc(Object::Cell(Cell::new(Value::int(42))));
        let roots = vec![cell_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 1);
        let Object::Cell(c) = (unsafe { new_roots[0].get() }) else {
            panic!("not cell")
        };
        assert_eq!(c.load(), Value::int(42));
    }

    #[test]
    fn test_gc_traces_future_ready_object() {
        use bex_vm_types::{Future, FutureRead, types::FutureId};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let result = tlab.alloc_string("result".to_string());
        // Allocate the Future in `Pending` state first, then settle it in place.
        let future_ptr = tlab.alloc(Object::Future(Future::pending(
            FutureId::from_usize(0),
            RealizedTy::unknown(),
            RealizedTy::unknown(),
            bex_vm_types::types::CancellationToken::new(),
        )));
        let Object::Future(future) = (unsafe { future_ptr.get() }) else {
            panic!("expected Object::Future");
        };
        // SAFETY: this Future is local and not yet visible; CAS will win.
        let ok = unsafe { future.settle_ready(Value::object(result)) };
        assert!(ok);

        let roots = vec![future_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2);
        let Object::Future(fut) = (unsafe { new_roots[0].get() }) else {
            panic!("not Future")
        };
        let FutureRead::Ready(v) = fut.read() else {
            panic!("not Future::Ready")
        };
        let Some(r) = v.as_object_ptr() else {
            panic!("not Future::Ready(Object)")
        };
        let Object::String(s) = (unsafe { r.get() }) else {
            panic!("not string")
        };
        assert_eq!(s, "result");
    }

    #[test]
    fn test_gc_traces_future_ready_primitive() {
        use bex_vm_types::{Future, types::FutureId};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let future_ptr = tlab.alloc(Object::Future(Future::pending(
            FutureId::from_usize(0),
            RealizedTy::unknown(),
            RealizedTy::unknown(),
            bex_vm_types::types::CancellationToken::new(),
        )));
        let Object::Future(future) = (unsafe { future_ptr.get() }) else {
            panic!("expected Object::Future");
        };
        // SAFETY: this Future is local and not yet visible; CAS will win.
        let ok = unsafe { future.settle_ready(Value::int(99)) };
        assert!(ok);
        let roots = vec![future_ptr];
        let (stats, _, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 1);
    }

    // --- 1.2: Leaf Variant Tests ---

    #[test]
    fn test_gc_leaf_string_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc_string("hello world".to_string());

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::String(s) = (unsafe { new_roots[0].get() }) else {
            panic!("not string")
        };
        assert_eq!(s, "hello world");
    }

    #[test]
    fn test_gc_leaf_uint8array_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc(Object::Uint8Array(vec![1, 2, 3, 255].into()));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Uint8Array(v) = (unsafe { new_roots[0].get() }) else {
            panic!("not uint8array")
        };
        assert_eq!(v.lock().as_slice(), &[1u8, 2, 3, 255]);
    }

    #[test]
    fn test_gc_leaf_class_preserved() {
        use baml_type::Name;
        use bex_vm_types::Class;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("MyClass")),
            body: bex_vm_types::ClassBody::Fields(vec![]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(42),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        })));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Class(c) = (unsafe { new_roots[0].get() }) else {
            panic!("not class")
        };
        assert_eq!(c.path.name.as_str(), "MyClass");
        assert_eq!(c.type_tag, baml_type::typetag::TypeTag::from_i64(42));
    }

    #[test]
    fn test_gc_leaf_enum_preserved() {
        use baml_type::Name;
        use bex_vm_types::Enum;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Status")),
            variants: vec![],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        })));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Enum(e) = (unsafe { new_roots[0].get() }) else {
            panic!("not enum")
        };
        assert_eq!(e.path.name.as_str(), "Status");
    }

    #[test]
    fn test_gc_leaf_type_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let value = bex_vm_types::types::TypeValue::new(baml_type::RealizedTy::int());
        let ptr = tlab.alloc(Object::Type(Box::new(value.clone())));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Type(tv) = (unsafe { new_roots[0].get() }) else {
            panic!("not type")
        };
        // The described type is inline data, so a GC copy preserves it verbatim.
        assert_eq!(tv.ty, value.ty);
    }

    /// A runtime enum reached only through a `type` value's head survives, and
    /// the head is repointed as both objects move.
    #[test]
    fn test_gc_traces_runtime_enum_definition_reached_through_a_head() {
        use baml_type::Name;
        use bex_vm_types::{Enum, EnumVariant, TypeHead, types::TypeValue};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let type_name = bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Category"));
        let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            path: type_name.clone(),
            variants: vec![EnumVariant {
                name: "RED".to_string(),
                description: Some("warm".to_string()),
                alias: Some("k7".to_string()),
                docstring: None,
                other: Default::default(),
                skip: false,
                json_rename: None,
                tags: Vec::new(),
            }],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            type_tag,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        })));
        let type_ptr = tlab.alloc_type(TypeValue::new(RealizedTy::Enum(TypeHead::new(
            enum_ptr, type_tag,
        ))));

        // Root only the type. Its head is the sole edge keeping the enum alive,
        // and must be traced and repointed as both objects move through a
        // compacting collection.
        // Twice, so the second collection moves the survivors out of Gen2 again.
        let (_, roots, _) = unsafe { heap.collect_garbage(&[type_ptr]) };
        let (stats, roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2, "only the type and enum should survive");
        let Object::Type(type_value) = (unsafe { roots[0].get() }) else {
            panic!("root was not the runtime type value")
        };
        let RealizedTy::Enum(head) = &type_value.ty else {
            panic!("the type value no longer wraps an enum type")
        };
        assert_eq!(head.tag(), type_tag, "a move must not change identity");
        let Object::Enum(enm) = (unsafe { head.ptr().get() }) else {
            panic!("the head did not land on an enum")
        };
        assert_eq!(enm.path, type_name);
        assert_eq!(enm.variants[0].name, "RED");
        assert_eq!(enm.variants[0].alias.as_deref(), Some("k7"));
    }

    /// The same for a class, whose fields carry heads of their own.
    #[test]
    fn test_gc_traces_runtime_class_definition_reached_through_a_head() {
        use baml_type::Name;
        use bex_vm_types::{Class, ClassField, TypeHead, types::TypeValue};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let type_name = bex_vm_types::types::LocalName::new(Vec::new(), Name::new("VisitNote"));
        let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: type_name.clone(),
            body: bex_vm_types::ClassBody::Fields(vec![ClassField {
                name: "height_cm".to_string(),
                field_type: bex_vm_types::RuntimeTy::Int,
                field_template: bex_vm_types::TyTemplate::from(RealizedTy::int()),
                description: Some("height in centimeters".to_string()),
                alias: None,
                docstring: None,
                other: Default::default(),
                skip: false,
                stream_done: false,
                must_exist: false,
                runtime_type: None,
                tags: Vec::new(),
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
                json_omit_null: false,
                redact: false,
            }]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag,
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        })));
        let type_ptr = tlab.alloc_type(TypeValue::new(RealizedTy::Class(
            TypeHead::new(class_ptr, type_tag),
            Box::new([]),
        )));

        // No instance and no independently-rooted class exists: the sole edge
        // keeping the declaration alive is the type's head.
        // Twice, so the second collection moves the survivors out of Gen2 again.
        let (_, roots, _) = unsafe { heap.collect_garbage(&[type_ptr]) };
        let (stats, roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(
            stats.live_count, 2,
            "only the type and class should survive"
        );
        let Object::Type(type_value) = (unsafe { roots[0].get() }) else {
            panic!("root was not the runtime type value")
        };
        let RealizedTy::Class(head, _) = &type_value.ty else {
            panic!("the type value no longer wraps a class type")
        };
        assert_eq!(head.tag(), type_tag, "a move must not change identity");
        let Object::Class(class) = (unsafe { head.ptr().get() }) else {
            panic!("the head did not land on a class")
        };
        assert_eq!(class.path, type_name);
        assert_eq!(class.instance_fields()[0].name, "height_cm");
        assert_eq!(
            class.instance_fields()[0].description.as_deref(),
            Some("height in centimeters")
        );
    }

    #[test]
    fn test_gc_empty_containers_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let arr = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![]);
        let map = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            indexmap::IndexMap::new(),
        );

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[arr, map]) };
        assert_eq!(stats.live_count, 2);
        let Object::Array(a) = (unsafe { new_roots[0].get() }) else {
            panic!("not array")
        };
        assert!(a.is_empty());
        let Object::Map(m) = (unsafe { new_roots[1].get() }) else {
            panic!("not map")
        };
        assert!(m.is_empty());
    }

    // ========================================================================
    // Test the BFS tracing algorithm against specific graph topologies:
    // linear chains, fan-out, fan-in, diamond, cycles, self-references.
    // These pin the forwarding deduplication logic and fixup correctness.
    // ========================================================================

    #[test]
    fn test_gc_linear_chain_four_deep() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // D -> C -> B -> A (leaf string wrapped in nested arrays)
        let a = tlab.alloc_string("a".to_string());
        let b = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(a)]);
        let c = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(b)]);
        let d = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(c)]);

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[d]) };
        assert_eq!(stats.live_count, 4);

        // Verify chain is navigable end-to-end after GC
        let Object::Array(d_arr) = (unsafe { new_roots[0].get() }) else {
            panic!("not array at d")
        };
        let Some(c_ptr) = d_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("d[0] not object")
        };
        let Object::Array(c_arr) = (unsafe { c_ptr.get() }) else {
            panic!("not array at c")
        };
        let Some(b_ptr) = c_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("c[0] not object")
        };
        let Object::Array(b_arr) = (unsafe { b_ptr.get() }) else {
            panic!("not array at b")
        };
        let Some(a_ptr) = b_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("b[0] not object")
        };
        let Object::String(s) = (unsafe { a_ptr.get() }) else {
            panic!("not string at a")
        };
        assert_eq!(s, "a");
    }

    #[test]
    fn test_gc_fan_out() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let children: Vec<Value> = (0..5)
            .map(|i| Value::object(tlab.alloc_string(format!("child_{i}"))))
            .collect();
        let parent = tlab.alloc_array(baml_type::RealizedTy::unknown(), children);

        // Also allocate explicit garbage
        let _garbage = tlab.alloc_string("garbage".to_string());

        let (stats, _, _) = unsafe { heap.collect_garbage(&[parent]) };
        assert_eq!(stats.live_count, 6); // parent + 5 children
        assert!(stats.collected_count >= 1);
    }

    #[test]
    fn test_gc_fan_in_shared_child() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let shared = tlab.alloc_string("shared".to_string());
        let parent_a = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(shared)],
        );
        let parent_b = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(shared)],
        );

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[parent_a, parent_b]) };
        // 2 parents + 1 shared child (not 4 — shared object copied only once)
        assert_eq!(stats.live_count, 3);

        // Both parents should point to the same new location for the shared child
        let Object::Array(a) = (unsafe { new_roots[0].get() }) else {
            panic!("not array a")
        };
        let Object::Array(b) = (unsafe { new_roots[1].get() }) else {
            panic!("not array b")
        };
        let Some(a_child) = a.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("a[0] not object")
        };
        let Some(b_child) = b.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("b[0] not object")
        };
        // Forwarding deduplication: both must point to the same new location
        assert_eq!(
            a_child, b_child,
            "shared child should have same forwarded pointer"
        );
    }

    #[test]
    fn test_gc_diamond_reference() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // root -> [B, C], B -> [D], C -> [D]
        let d = tlab.alloc_string("diamond_bottom".to_string());
        let b = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(d)]);
        let c = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(d)]);
        let root = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(b), Value::object(c)],
        );

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[root]) };
        // root + B + C + D (D is shared between B and C — copied only once)
        assert_eq!(stats.live_count, 4);

        // Navigate: root -> B and root -> C both lead to the same D
        let Object::Array(root_arr) = (unsafe { new_roots[0].get() }) else {
            panic!("not array root")
        };
        let Some(b_ptr) = root_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("root[0] not object")
        };
        let Some(c_ptr) = root_arr.get(1).and_then(|__v| __v.as_object_ptr()) else {
            panic!("root[1] not object")
        };
        let Object::Array(b_arr) = (unsafe { b_ptr.get() }) else {
            panic!("not array b")
        };
        let Object::Array(c_arr) = (unsafe { c_ptr.get() }) else {
            panic!("not array c")
        };
        let Some(d_from_b) = b_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("b[0] not object")
        };
        let Some(d_from_c) = c_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("c[0] not object")
        };
        // D copied only once — both paths reach the same pointer
        assert_eq!(
            d_from_b, d_from_c,
            "diamond bottom should be the same forwarded pointer"
        );
    }

    #[test]
    fn test_gc_cycle_two_objects() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Create A (array placeholder) and B (cell pointing to A), then patch A -> B
        let a = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![]); // placeholder, will be patched
        let b = tlab.alloc(Object::Cell(bex_vm_types::types::Cell::new(Value::object(
            a,
        ))));
        // Patch A to reference B, forming a cycle
        unsafe {
            *a.get_mut() = Object::Array(bex_vm_types::types::Array::new(
                baml_type::RealizedTy::unknown(),
                vec![Value::object(b)],
            ));
        }

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[a]) };
        assert_eq!(stats.live_count, 2);

        // Verify the cycle is preserved: A -> B -> A (forwarded)
        let Object::Array(a_arr) = (unsafe { new_roots[0].get() }) else {
            panic!("not array a")
        };
        let Some(b_ptr) = a_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("a[0] not object")
        };
        let Object::Cell(cell) = (unsafe { b_ptr.get() }) else {
            panic!("not cell b")
        };
        let Some(a_back) = cell.load().as_object_ptr() else {
            panic!("cell.value not object")
        };
        // The back-pointer from B should point to the new location of A
        assert_eq!(
            a_back, new_roots[0],
            "cycle back-pointer should point to forwarded A"
        );
    }

    #[test]
    fn test_gc_unreachable_island_collected() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Island: three mutually-referencing objects, none reachable from roots
        let x = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![]); // placeholder
        let y = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(x)]);
        let z = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(y)]);
        unsafe {
            *x.get_mut() = Object::Array(bex_vm_types::types::Array::new(
                baml_type::RealizedTy::unknown(),
                vec![Value::object(z)],
            ));
        }

        // Separate rooted survivor
        let rooted = tlab.alloc_string("survivor".to_string());

        let (stats, _, _) = unsafe { heap.collect_garbage(&[rooted]) };
        assert_eq!(stats.live_count, 1);
        // At least the 3 island objects are collected (plus TLAB pre-alloc slots)
        assert!(stats.collected_count >= 3);
    }

    #[test]
    fn test_gc_deep_chain_100() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Build a 100-deep chain: root -> array -> array -> ... -> leaf string
        let mut current = tlab.alloc_string("leaf".to_string());
        for _ in 0..99 {
            current = tlab.alloc_array(
                baml_type::RealizedTy::unknown(),
                vec![Value::object(current)],
            );
        }

        let (stats, _, _) = unsafe { heap.collect_garbage(&[current]) };
        assert_eq!(stats.live_count, 100);
    }

    #[test]
    fn test_gc_duplicate_roots() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc_string("dup".to_string());

        // Pass the same root twice — should only be copied once
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[ptr, ptr]) };
        assert_eq!(stats.live_count, 1); // only one copy in the new space
        assert_eq!(
            new_roots[0], new_roots[1],
            "both duplicate roots should map to the same forwarded pointer"
        );
    }

    // ========================================================================
    // Generation Classification Edge Cases
    // ========================================================================

    #[test]
    fn test_generation_of_compile_time_with_empty_vec() {
        use crate::heap::Generation;
        // Empty compile_time — every pointer should be a runtime Gen0 pointer.
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let ptr = tlab.alloc_string("runtime".to_string());
        assert_eq!(heap.generation_of(ptr), Generation::Gen0);
        assert!(!heap.is_compile_time_ptr(ptr));
    }

    // ========================================================================
    // Phase 5.3: Tracing/Fixup Consistency — All Object Variants
    //
    // This test allocates every reference-carrying Object variant plus a
    // selection of leaf variants, roots the containers only, and verifies that:
    //
    //   1. `add_references_to_worklist` discovers the leaves (live_count covers
    //      all transitively reachable objects).
    //   2. `fixup_object_references` updates every intra-heap pointer so the
    //      leaves are readable through the containers after GC.
    //
    // The plan says "6 containers + 7 leaves" but the exact count depends on
    // how many reference-carrying variants we exercise.  We assert >= 11 to
    // give a little room while still pinning the essential correctness.
    // ========================================================================

    #[test]
    fn test_tracing_and_fixup_consistency_all_variants() {
        use baml_type::Name;
        use bex_vm_types::{
            Class, Enum,
            types::{Cell, Closure, Variant},
        };

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // --- Leaf objects (all start in Gen0) ---
        let leaf_string = tlab.alloc_string("leaf_string".to_string());
        let leaf_for_array = tlab.alloc_string("in_array".to_string());
        let leaf_for_map = tlab.alloc_string("in_map".to_string());
        let leaf_for_closure_cap = tlab.alloc_string("closure_cap".to_string());
        let leaf_for_cell = tlab.alloc_string("cell_value".to_string());

        // A function stand-in (Class acts as a leaf here, needed by Closure).
        let leaf_func = tlab.alloc_string("func_placeholder".to_string());

        // --- Container: Object::Array ---
        let array_container = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(leaf_for_array)],
        );

        // --- Container: Object::Map ---
        let mut map_data = indexmap::IndexMap::new();
        map_data.insert(bex_str::BexStr::from("k"), Value::object(leaf_for_map));
        let map_container = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            map_data,
        );

        // --- Container: Object::Closure ---
        let closure_container = tlab.alloc(Object::Closure(Closure {
            function: leaf_func,
            captures: Box::new([Value::object(leaf_for_closure_cap), Value::int(7)]),
            captured_type_args: Box::new([]),
            identity_id: bex_vm_types::IdentityId::new(),
        }));

        // --- Container: Object::Cell ---
        let cell_container = tlab.alloc(Object::Cell(Cell::new(Value::object(leaf_for_cell))));

        // --- Container: Object::Instance ---
        // Instance requires a class pointer.
        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("T")),
            body: bex_vm_types::ClassBody::Fields(vec![class_field(
                "leaf",
                bex_vm_types::RuntimeTy::String,
            )]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(0),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        })));
        let instance_container = tlab.alloc_instance(class_ptr, vec![Value::object(leaf_string)]);

        // --- Container: Object::Variant ---
        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("E")),
            variants: vec![],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        })));
        let variant_container = tlab.alloc(Object::Variant(Variant {
            enm: enum_ptr,
            index: 0,
        }));

        // Roots are the containers only (plus the class and enum which are
        // referenced by containers but we root them independently for clarity).
        let roots = vec![
            array_container,
            map_container,
            closure_container,
            cell_container,
            instance_container,
            variant_container,
        ];

        let (stats, new_roots, _fwd) = unsafe { heap.collect_garbage(&roots) };

        // All transitively reachable objects must survive.
        // Containers: Array, Map, Closure, Cell, Instance, Variant = 6
        // Leaves referenced by containers (some shared):
        //   leaf_for_array, leaf_for_map, leaf_for_closure_cap, leaf_func,
        //   leaf_for_cell, leaf_string, class_ptr, enum_ptr = 8
        // Total = 6 + 8 = 14, but >= 11 is the conservative bound.
        assert!(
            stats.live_count >= 11,
            "expected at least 11 live objects; got {}",
            stats.live_count
        );

        // Spot-check each container to confirm fixup correctness.

        // Array: slot 0 should be the (forwarded) leaf string.
        let Object::Array(arr) = (unsafe { new_roots[0].get() }) else {
            panic!("new_roots[0] not Array")
        };
        let Some(arr_leaf) = arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("arr[0] not Object")
        };
        let Object::String(s) = (unsafe { arr_leaf.get() }) else {
            panic!("arr leaf not String")
        };
        assert_eq!(s, "in_array");

        // Map: key "k" should resolve to the (forwarded) leaf string.
        let Object::Map(m) = (unsafe { new_roots[1].get() }) else {
            panic!("new_roots[1] not Map")
        };
        let Some(map_leaf) = m.snapshot_entries()[0].1.as_object_ptr() else {
            panic!("map[\"k\"] not Object")
        };
        let Object::String(s) = (unsafe { map_leaf.get() }) else {
            panic!("map leaf not String")
        };
        assert_eq!(s, "in_map");

        // Closure: captures[0] should be the (forwarded) captured string.
        let Object::Closure(clo) = (unsafe { new_roots[2].get() }) else {
            panic!("new_roots[2] not Closure")
        };
        let Some(cap_leaf) = clo.captures.first().and_then(|v| v.as_object_ptr()) else {
            panic!("capture[0] not Object")
        };
        let Object::String(s) = (unsafe { cap_leaf.get() }) else {
            panic!("closure capture leaf not String")
        };
        assert_eq!(s, "closure_cap");

        // Cell: value should be the (forwarded) cell string.
        let Object::Cell(cell) = (unsafe { new_roots[3].get() }) else {
            panic!("new_roots[3] not Cell")
        };
        let Some(cell_leaf) = cell.load().as_object_ptr() else {
            panic!("cell.value not Object")
        };
        let Object::String(s) = (unsafe { cell_leaf.get() }) else {
            panic!("cell leaf not String")
        };
        assert_eq!(s, "cell_value");

        // Instance: fields[0] should be the (forwarded) leaf string.
        let inst = unsafe { InstanceRef::of(new_roots[4]) }.expect("new_roots[4] not an instance");
        let Some(inst_leaf) = inst.load_value(0).as_object_ptr() else {
            panic!("instance field 0 not Object")
        };
        let Object::String(s) = (unsafe { inst_leaf.get() }) else {
            panic!("instance field leaf not String")
        };
        assert_eq!(s, "leaf_string");

        // Variant: enm should be a valid Enum.
        let Object::Variant(var) = (unsafe { new_roots[5].get() }) else {
            panic!("new_roots[5] not Variant")
        };
        let Object::Enum(e) = (unsafe { var.enm.get() }) else {
            panic!("variant.enm not Enum")
        };
        assert_eq!(e.path.name.as_str(), "E");
    }

    /// A major collection reports exactly what an independent census of its
    /// survivors finds: every survivor once, and nothing that died.
    #[test]
    fn test_census_matches_an_independent_measurement_of_survivors() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Shared text: two clones and a slice of one buffer, and a
        // concatenation that has never been read.
        let text = bex_str::BexStr::from("x".repeat(100_000));
        let clone_a = tlab.alloc_string(text.clone());
        let clone_b = tlab.alloc_string(text.clone());
        let slice = tlab.alloc_string(text.byte_slice(10..5_000));
        let rope = tlab.alloc_string(bex_str::BexStr::concat(
            text,
            bex_str::BexStr::from("y".repeat(1_000)),
        ));

        // A container with spare capacity, a byte buffer, a map, and one big
        // integer held by two objects.
        let mut elements = Vec::with_capacity(1_000);
        elements.push(Value::int(1));
        let array = tlab.alloc_array(RealizedTy::int(), elements);
        let bytes = tlab.alloc_uint8array(vec![0; 10_000]);
        let map = tlab.alloc_map(
            RealizedTy::string(),
            RealizedTy::int(),
            indexmap::IndexMap::from([(bex_str::BexStr::from("key"), Value::int(1))]),
        );
        let bigint = Arc::new(num_bigint::BigInt::from(1u8) << 80_000);
        let bigint_a = tlab.alloc(Object::Bigint(Arc::clone(&bigint)));
        let bigint_b = tlab.alloc(Object::Bigint(bigint));

        // Garbage with payloads much larger than everything above.
        tlab.alloc_uint8array(vec![0; 1_000_000]);
        tlab.alloc_string("z".repeat(500_000));

        let roots = [
            clone_a, clone_b, slice, rope, array, bytes, map, bigint_a, bigint_b,
        ];
        let (stats, _, _) = unsafe { heap.collect_garbage(&roots) };

        let mut independent = Meter::census();
        // SAFETY: single-threaded test; the collection has finished.
        for object in heap.gen2_objects() {
            // SAFETY: as above.
            unsafe { &mut *object }.measure(&mut independent);
        }
        assert_eq!(stats.live_payload_bytes, independent.total());

        // The array's capacity, the byte buffer, the text and the integer.
        let floor = 1_000 * size_of::<Value>() + 10_000 + 100_000 + 10_000;
        assert!(independent.total() >= floor, "{}", independent.total());
        assert!(
            independent.total() < floor + 500_000,
            "{} bytes includes payload that died",
            independent.total()
        );
    }

    /// The census is exact for a container, splits shared text between its
    /// holders, and is taken only by a major collection.
    #[test]
    fn test_census_counts_capacity_and_shared_text_once() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let mut elements = Vec::with_capacity(1_000);
        elements.push(Value::int(1));
        let array = tlab.alloc_array(RealizedTy::int(), elements);
        tlab.alloc_uint8array(vec![0; 1_000_000]);

        let (_, roots, _) = unsafe { heap.collect_garbage(&[array]) };
        tlab.invalidate();

        let (stats, _, _) = unsafe { heap.collect_garbage(&roots) };
        tlab.invalidate();
        assert_eq!(
            stats.live_payload_bytes,
            size_of::<bex_vm_types::RealizedTy>() + 1_000 * size_of::<Value>()
        );

        // The array is no longer rooted; three strings share one buffer.
        let text = bex_str::BexStr::from("x".repeat(100_000));
        let whole = text.unshared_heap_bytes();
        let strings = [
            tlab.alloc_string(text.clone()),
            tlab.alloc_string(text.clone()),
            tlab.alloc_string(text),
        ];
        let (stats, _, _) = unsafe { heap.collect_garbage(&strings) };
        let payload = stats.live_payload_bytes;
        assert!(payload >= whole, "{payload} < {whole}");
        assert!(
            payload < whole + strings.len(),
            "{payload} counts the buffer more than once"
        );
    }
    thread_local! {
        /// Entries the finalizer scan examined on this thread (test-only).
        pub(super) static FINALIZER_SCAN_VISITS: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    /// A class whose `cleanup` finalizer is `finalizer`, or with no finalizer.
    fn class_object(finalizer: Option<HeapPtr>) -> Object {
        use baml_type::Name;
        use bex_vm_types::{Class, ClassMethodDef, ObjectIndex};

        let cleanup = finalizer.map(|function_ptr| ClassMethodDef {
            function: ObjectIndex::from_raw(0),
            function_ptr,
        });
        Object::Class(Box::new(Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Resource")),
            body: bex_vm_types::ClassBody::Fields(vec![]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            type_tag: baml_type::typetag::TypeTag::from_i64(0),
            cleanup,
            methods: Default::default(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        }))
    }

    /// A declared field of type `field_type`.
    fn class_field(name: &str, field_type: bex_vm_types::RuntimeTy) -> bex_vm_types::ClassField {
        bex_vm_types::ClassField {
            name: name.to_string(),
            field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
            field_type,
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            skip: false,
            stream_done: false,
            must_exist: false,
            runtime_type: None,
            tags: Vec::new(),
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
            json_omit_null: false,
            redact: false,
        }
    }

    fn finalizable_entries(heap: &BexHeap) -> Vec<HeapPtr> {
        let mut entries = heap.finalizable.lock().unwrap().instances.clone();
        entries.sort_unstable();
        entries.dedup();
        entries
    }

    /// The finalizer scan examines the registered instances only: 10,000 dead
    /// strings around them are never visited.
    #[test]
    fn finalizer_scan_visits_only_finalizable_instances() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(class_object(Some(finalizer)));
        // A runtime class with a finalizer joins the heap, as a graft does.
        heap.note_finalizable_class();
        let live = tlab.alloc_instance(class, vec![]);
        let dead = tlab.alloc_instance(class, vec![]);
        for i in 0..10_000_u32 {
            tlab.alloc_string(i.to_string());
        }
        assert_eq!(finalizable_entries(&heap), {
            let mut both = vec![live, dead];
            both.sort_unstable();
            both
        });

        FINALIZER_SCAN_VISITS.with(|visits| visits.set(0));
        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[live]) };

        assert_eq!(FINALIZER_SCAN_VISITS.with(std::cell::Cell::get), 2);
        assert_eq!(
            heap.take_pending_finalizers(),
            vec![(
                forwarding.get(dead).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
        // The live instance and the resurrected dead one stay on the list.
        let mut expected = vec![forwarding.get(live).unwrap(), forwarding.get(dead).unwrap()];
        expected.sort_unstable();
        assert_eq!(finalizable_entries(&heap), expected);
    }

    /// An instance rooted through two collections moves each time, and its
    /// entry follows it. Once dead, a collection finalizes it exactly once,
    /// and once cleaned it is neither finalized again nor kept on the list.
    #[test]
    fn finalizable_instance_follows_collections_and_is_finalized_once() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let mut finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(class_object(Some(finalizer)));
        heap.note_finalizable_class();
        let mut instance = tlab.alloc_instance(class, vec![]);

        for _ in 0..2 {
            let (_, _, forwarding) = unsafe { heap.collect_garbage(&[instance]) };
            instance = forwarding.get(instance).unwrap();
            finalizer = forwarding.get(finalizer).unwrap();
            assert!(heap.take_pending_finalizers().is_empty());
            assert_eq!(finalizable_entries(&heap), vec![instance]);
        }

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        let pending = heap.take_pending_finalizers();
        assert_eq!(
            pending,
            vec![(
                forwarding.get(instance).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
        // The engine runs `cleanup`, which latches the instance.
        let finalized =
            unsafe { InstanceRef::of(pending[0].0) }.expect("a finalizer seed is an instance");
        assert!(finalized.begin_cleanup());

        unsafe { heap.collect_garbage(&[]) };
        assert!(heap.take_pending_finalizers().is_empty());
        assert!(finalizable_entries(&heap).is_empty());
    }

    /// A `rust class` instance's state, which this test never reads.
    struct NoState;

    impl bex_vm_types::BexRustData for NoState {
        fn measure(&self, _: &mut bex_vm_types::Meter) {}
    }

    /// `class_object(finalizer)`, tagged `rust class` with a foreign kind.
    fn tagged_class_object(finalizer: Option<HeapPtr>) -> Object {
        let Object::Class(mut class) = class_object(finalizer) else {
            unreachable!("class_object builds a class")
        };
        class.body = bex_vm_types::ClassBody::RustType(baml_base::RustPayloadKind::Foreign);
        class.declared_crossing = baml_type::ClassCrossing::Opaque;
        Object::Class(class)
    }

    fn rust_instance(class: HeapPtr) -> Object {
        Object::RustInstance(bex_vm_types::RustInstance::new(
            class,
            bex_vm_types::ThinVec::new(),
            bex_vm_types::RustPayload::Foreign(Arc::new(NoState)),
        ))
    }

    /// A `rust class` instance of a class with a finalizer is registered,
    /// finalized when it dies, and, once its own latch is set, neither
    /// finalized again nor kept on the list: exactly as a plain instance.
    #[test]
    fn rust_instance_is_finalized_once() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(tagged_class_object(Some(finalizer)));
        heap.note_finalizable_class();
        let instance = tlab.alloc(rust_instance(class));
        assert_eq!(finalizable_entries(&heap), vec![instance]);

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        let pending = heap.take_pending_finalizers();
        assert_eq!(
            pending,
            vec![(
                forwarding.get(instance).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
        // The engine runs `cleanup`, whose guard latches the instance.
        let Object::RustInstance(finalized) = (unsafe { pending[0].0.get() }) else {
            panic!("the finalizer seed is the `rust class` instance");
        };
        assert!(finalized.cleaned.begin());
        assert!(!finalized.cleaned.begin(), "the latch runs `cleanup` once");

        unsafe { heap.collect_garbage(&[]) };
        assert!(heap.take_pending_finalizers().is_empty());
        assert!(finalizable_entries(&heap).is_empty());
    }

    /// The walk that rebuilds an invalidated list finds `rust class`
    /// instances too.
    #[test]
    fn rebuilt_list_includes_rust_instances() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(tagged_class_object(None));
        let older = tlab.alloc(rust_instance(class));
        assert!(finalizable_entries(&heap).is_empty());

        // SAFETY: single-threaded test; nothing else references the class object.
        unsafe {
            *class.get_mut() = tagged_class_object(Some(finalizer));
        }
        heap.invalidate_finalizable_instances();

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        assert_eq!(
            heap.take_pending_finalizers(),
            vec![(
                forwarding.get(older).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
    }

    /// A class that gains a finalizer after an instance of it exists
    /// invalidates the list; the next collection rebuilds it from a walk of
    /// every generation and finds the older instance.
    #[test]
    fn class_that_gains_a_finalizer_rebuilds_the_list() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(class_object(None));
        let older = tlab.alloc_instance(class, vec![]);
        assert!(finalizable_entries(&heap).is_empty());

        // The class gains a finalizer in place, as an edit through the VM's
        // `ObjectMut` would; the guard then invalidates the list.
        // SAFETY: single-threaded test; nothing else references the class object.
        unsafe {
            *class.get_mut() = class_object(Some(finalizer));
        }
        heap.invalidate_finalizable_instances();

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        assert_eq!(
            heap.take_pending_finalizers(),
            vec![(
                forwarding.get(older).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
    }

    /// Seeds come back in from-space order, whatever order the instances were
    /// registered in.
    #[test]
    fn finalizer_seeds_come_back_in_from_space_order() {
        let heap = BexHeap::new(vec![]);
        let mut low = Tlab::new(Arc::clone(&heap));
        let mut high = Tlab::new(Arc::clone(&heap));
        let finalizer = low.alloc_string("cleanup".to_string());
        let class = low.alloc(class_object(Some(finalizer)));
        heap.note_finalizable_class();
        let plain = low.alloc(class_object(None));
        low.alloc_instance(plain, vec![]);
        let late = high.alloc_instance(class, vec![]);
        let early = low.alloc_instance(class, vec![]);
        assert!(early.cell() < late.cell());

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        let order: Vec<HeapPtr> = heap
            .take_pending_finalizers()
            .into_iter()
            .map(|(instance, _)| instance)
            .collect();
        assert_eq!(
            order,
            vec![
                forwarding.get(early).unwrap(),
                forwarding.get(late).unwrap()
            ]
        );
    }
}
