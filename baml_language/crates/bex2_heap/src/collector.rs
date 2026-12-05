//! Stop-The-World Cheney two-space copying collector redesigned cleanly around
//! `bex2_heap_types`:
//!
//! - Open-world [`TruncatedTypeTag`] tracing (`val.is_object()`, preserving
//!   exact [`bex2_heap_types::ValueHeader`] including user tags `>= 33` and `IS_PANIC`).
//! - Uniform post-STW [`bex2_heap_types::Mut::entomb`] via [`PendingEntombs`]
//!   (ZERO drops during STW; old semi-space stays alive until entombing completes).
//! - Cleanup-instance revival via `ClassObject::cleanup: Option<u32>`.
//! - Accurate scanning of ALL 29 `ObjectLayout`s including 8-byte `ClosureCapture`s
//!   and `HostClosureObject` (`return_ty`, `throws_ty`, `params`).
//! - First-class `PackageArena` root scanning (`PackageObject::global_consts`)
//!   plus extensible `ExtraRootVisitorFn` hooks.

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{OnceLock, atomic::Ordering},
    time::Instant,
};

fn gc_stats_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("BAML_GC_STATS")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    })
}

use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, BoundMethodObject, BytesObject, CellObject, ClassObject,
    ClosureObject, EnumVariantObject, FutureObject, HostClosureObject, InstanceObject,
    MapEntriesObject, MapObject, Object, ObjectHeader, ObjectLayout, PackageArena,
    RealizedFunctionObject, RustInstanceObject, StringObject, ThinPtr, TombstoneObject,
    TupleObject, Value,
};
#[cfg(feature = "checks")]
use bex2_heap_types::{ObjectHeaderFlags, ValueHeaderFlags};

use crate::{
    heap::{Heap, SPACE_PER_LIVE},
    layout::{VALUE_ALIGN, WORD_SIZE, checked_align_up_16, prefix_mut},
    space::{LINEAR_GROWTH_THRESHOLD, Space, next_space_size_for},
    stack_maps::{AnchorSegment, ROOT_IS_VALUE, STACK_MAP_VALUE, StackMaps},
};

const _: () = assert!(std::mem::size_of::<Option<ThinPtr<Object>>>() == WORD_SIZE);

/// Visitor passed to an optional [`ExtraRootVisitorFn`] callback so external
/// subsystems (such as `bex2_scheduler` walking suspended tasks or a runtime
/// walking global tables) participate in Cheney copying.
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
/// outside registered [`crate::Mutator`]s (e.g., suspended scheduler tasks).
pub type ExtraRootVisitorFn = unsafe fn(context: *const c_void, visitor: &mut dyn RootVisitor);

/// Per-[`crate::Mutator`] root slice collected while all mutators are stopped.
pub struct MutatorRootSet {
    pub anchor_head: *const AnchorSegment,
    pub root_values_ptr: *mut Value,
    pub root_values_len: usize,
    pub external_roots_ptr: *const usize,
    pub external_roots_len: usize,
    pub local_droppables: *mut Vec<ThinPtr<Object>>,
    pub ext_ptr: *mut c_void,
    pub visit_ext_roots: Option<unsafe fn(*mut c_void, &mut dyn RootVisitor)>,
}

/// Complete Stop-The-World root set across all registered mutators and extra visitors.
pub struct StopTheWorldRoots<'a> {
    pub stack_maps: &'a StackMaps,
    pub mutators: &'a [MutatorRootSet],
    pub extra_visitors: &'a [(ExtraRootVisitorFn, *const c_void)],
}

/// Batch of unreachable droppable objects living in a retired semi-space
/// (`old_space`), held alive until **after** the Stop-The-World pause resumes
/// so every dead object can be uniformly dropped via `old_ptr.as_mut().entomb()`.
pub struct PendingEntombs {
    old_space: Option<Space>,
    dead: Vec<ThinPtr<Object>>,
}

unsafe impl Send for PendingEntombs {}

impl PendingEntombs {
    /// Number of dead droppable objects queued in this batch.
    #[inline]
    pub fn len(&self) -> usize {
        self.dead.len()
    }

    /// Returns `true` if no dead objects are queued.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.dead.is_empty()
    }

    /// Entombs every remaining dead object (popping each before calling `entomb()`
    /// so a panicking destructor never causes double-entombment).
    fn entomb_remaining(&mut self) {
        while let Some(obj) = self.dead.pop() {
            unsafe { obj.as_mut().entomb() };
        }
    }

    /// Runs `entomb()` on every dead object in this retired semi-space and
    /// recycles `old_space` back to `heap`.
    pub fn entomb_all(mut self, heap: &Heap) {
        self.entomb_remaining();
        if let Some(space) = self.old_space.take() {
            heap.recycle_space(space);
        }
    }
}

impl Drop for PendingEntombs {
    fn drop(&mut self) {
        // Ensure all dead objects are entombed before `self.old_space` is freed,
        // even if a previous destructor panicked or the caller dropped early.
        self.entomb_remaining();
        // `self.old_space` drops automatically here.
    }
}

/// An unreachable `InstanceObject` whose `ClassObject::cleanup` was `Some(idx)`,
/// revived into `to_space` (along with its transitive object graph) so its
/// cleanup method can run safely post-STW.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanupInstance {
    /// Relocated `to_space` pointer to the revived [`InstanceObject`].
    pub instance: ThinPtr<InstanceObject>,
    /// Index into `ClassObject::methods` from `ClassObject::cleanup`.
    pub cleanup_method_index: u32,
}

/// Result of [`collect_stop_the_world`], consumed **after** resuming mutators.
pub struct CollectOutcome {
    /// Retired semi-space batches whose unreachable droppable objects must be
    /// entombed post-STW via [`Self::run_post_stw_entombs`].
    pub pending_entombs: Vec<PendingEntombs>,
    /// Revived cleanup-registered instances whose cleanup methods should run post-STW.
    pub cleanup_instances: Vec<CleanupInstance>,
    /// Live bytes retained in the new active semi-space.
    pub live_bytes: usize,
}

impl CollectOutcome {
    /// Total unreachable droppable objects queued for post-STW `entomb()`.
    pub fn freed_droppable_count(&self) -> usize {
        self.pending_entombs.iter().map(PendingEntombs::len).sum()
    }

    /// Entombs all queued unreachable droppable objects outside the STW pause
    /// and recycles their retired semi-spaces back to `heap`.
    pub fn run_post_stw_entombs(&mut self, heap: &Heap) {
        for batch in self.pending_entombs.drain(..) {
            batch.entomb_all(heap);
        }
    }
}

/// Computes the exact 16-byte-aligned byte size of any live heap object at `addr`
/// using [`bex2_heap_types::Ref::size_in_bytes`].
#[inline]
pub unsafe fn object_byte_size(addr: usize) -> usize {
    let ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    unsafe { ptr.as_ref() }.size_in_bytes()
}

/// Runs a full Stop-The-World Cheney collection across all mutators, registered
/// `PackageArena`s, and extra root visitors, ensuring at least `needed` bytes
/// remain free in the new active semi-space.
///
/// # Safety
/// Must ONLY be called while all [`crate::Mutator`]s are stopped at safepoints
/// or pinned with `SAFEPOINT_STW_HOLD`.
pub unsafe fn collect_stop_the_world(
    heap: &Heap,
    roots: &StopTheWorldRoots<'_>,
    needed: usize,
) -> CollectOutcome {
    let mut outcome = CollectOutcome {
        pending_entombs: Vec::new(),
        cleanup_instances: Vec::new(),
        live_bytes: 0,
    };

    let stats_start = gc_stats_enabled().then(Instant::now);
    let spaces = unsafe { &mut *heap.spaces.get() };
    let old_space_size = spaces.space.size;
    let used = heap
        .bump
        .load(Ordering::Acquire)
        .saturating_sub(spaces.space.start as usize);

    let mut live = unsafe { copy_into(heap, spaces, roots, used, &mut outcome) };
    let mut passes = 1u32;

    // Compute next semi-space size (power-of-two 4x below 16 MiB live; 2x + 1 MiB
    // steps for larger live sets to cap RAM multiplier without sacrificing hot
    // nursery flip frequency; shrinks back toward `initial_space_size` when live drops).
    let live_plus_needed = live.saturating_add(needed);
    let multiplier = if live_plus_needed >= LINEAR_GROWTH_THRESHOLD / 2 {
        2
    } else {
        SPACE_PER_LIVE
    };
    let target = live_plus_needed.saturating_mul(multiplier);
    let rounded_target = next_space_size_for(target).max(spaces.initial_space_size);
    if rounded_target > spaces.space.size {
        // Growth hysteresis: step up by at least 25% so steady linear growth above
        // `LINEAR_GROWTH_THRESHOLD` reuses `spare` across many cycles instead of
        // `munmap`/`mmap`ing on every single GC.
        let min_growth = spaces.space.size.saturating_add(spaces.space.size / 4);
        spaces.next_space_size =
            next_space_size_for(rounded_target.max(min_growth)).max(spaces.initial_space_size);
    } else if rounded_target <= spaces.space.size / 2 {
        spaces.next_space_size = rounded_target;
    } else {
        spaces.next_space_size = spaces.space.size;
    }
    // Immediately unmap any cached spare that can never satisfy the next GC.
    if spaces.spare.as_ref().is_some_and(|s| {
        s.size < spaces.next_space_size || s.size > spaces.next_space_size.saturating_mul(2)
    }) {
        spaces.spare = None;
    }

    if live.saturating_add(needed) > spaces.space.size {
        passes = 2;
        live = unsafe {
            copy_into(
                heap,
                spaces,
                roots,
                live.saturating_add(needed),
                &mut outcome,
            )
        };
    }

    if let Some(t0) = stats_start {
        let gc_num = heap.collections();
        let spare_sz = spaces.spare.as_ref().map_or(0, |s| s.size);
        let pending_sz: usize = outcome
            .pending_entombs
            .iter()
            .filter_map(|p| p.old_space.as_ref())
            .map(|s| s.size)
            .sum();
        let dead_drop = outcome.freed_droppable_count();
        let (mut d_str, mut d_slice, mut d_bytes, mut d_type, mut d_hclo, mut d_rust) =
            (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        for batch in &outcome.pending_entombs {
            for &obj in &batch.dead {
                match unsafe { obj.as_ref() }.layout() {
                    ObjectLayout::String => d_str += 1,
                    ObjectLayout::StringSlice => d_slice += 1,
                    ObjectLayout::Bytes => d_bytes += 1,
                    ObjectLayout::Type => d_type += 1,
                    ObjectLayout::HostClosure => d_hclo += 1,
                    ObjectLayout::RustInstance => d_rust += 1,
                    _ => {}
                }
            }
        }
        let live_drop = heap.droppable_objects.lock().unwrap().len();
        let ext_live = heap.external_bytes_live.load(Ordering::Relaxed);
        #[allow(clippy::print_stderr, clippy::cast_precision_loss)]
        {
            eprintln!(
                "[bex2-gc #{gc_num}] passes={passes} used={:.1}M/{:.1}M -> live={:.1}M/{:.1}M (free={:.1}M, next={:.1}M, spare={:.1}M, pending={:.1}M) ext_live={:.1}M drop={live_drop} (dead={dead_drop}: str={d_str} slice={d_slice} bytes={d_bytes} type={d_type} hclo={d_hclo} rust={d_rust}) pause={:.2}ms",
                used as f64 / 1_048_576.0,
                old_space_size as f64 / 1_048_576.0,
                live as f64 / 1_048_576.0,
                spaces.space.size as f64 / 1_048_576.0,
                spaces.space.size.saturating_sub(live) as f64 / 1_048_576.0,
                spaces.next_space_size as f64 / 1_048_576.0,
                spare_sz as f64 / 1_048_576.0,
                pending_sz as f64 / 1_048_576.0,
                ext_live as f64 / 1_048_576.0,
                t0.elapsed().as_secs_f64() * 1000.0,
            );
        }
    }

    outcome.live_bytes = live;
    outcome
}

#[inline]
unsafe fn read_forwarded(addr: usize) -> Option<ThinPtr<Object>> {
    let obj_ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    if unsafe { obj_ptr.as_ref() }.layout() == ObjectLayout::Tombstone {
        unsafe { obj_ptr.cast::<TombstoneObject>().as_ref() }.forward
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
    outcome: &mut CollectOutcome,
) -> usize {
    let required = checked_align_up_16(spaces.next_space_size.max(min_size).max(VALUE_ALIGN))
        .expect("to-space size overflow");

    // Reuse a cached spare (either direct `spaces.spare` or post-entomb `recycled_spare`)
    // when it fits without being wildly oversized (allowing shrinkage).
    let candidate_spare = spaces
        .spare
        .take()
        .or_else(|| heap.recycled_spare.lock().unwrap().take());
    let to_space = match candidate_spare {
        Some(spare) if spare.size >= required && spare.size <= required.saturating_mul(2) => {
            if spare.size > LINEAR_GROWTH_THRESHOLD {
                spare.reclaim_for_reuse();
            }
            spare
        }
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

    // 1. Walk registered `PackageArena` roots (`PackageObject::global_consts`).
    {
        let arenas_guard = heap.arenas.lock().unwrap();
        for entry in arenas_guard.iter() {
            let arena_ref = unsafe { entry.arena.as_ref().get() };
            let data_base = unsafe { PackageArena::data_ptr(entry.arena) };
            for &pkg_ptr in &entry.packages {
                let pkg_ref = unsafe { pkg_ptr.as_ref() };
                if let Some(consts) = pkg_ref.global_consts.entries(arena_ref) {
                    for (_, val_ref) in consts {
                        // Derive `*mut Value` from `PackageArena::data_ptr` (inside
                        // `UnsafeCell<u8>`) so in-place relocation is sound.
                        let val_addr = (&raw const *val_ref) as usize;
                        let val_ptr = data_base.with_addr(val_addr).cast::<Value>();
                        unsafe { copier.forward_value(val_ptr, false) };
                    }
                }
            }
        }
    }

    // 2. Walk every registered Mutator's stack anchors, root_values, external_roots, and Ext roots.
    for mutator in roots.mutators {
        unsafe { copier.walk_stack(roots.stack_maps, mutator.anchor_head) };

        if !mutator.root_values_ptr.is_null() {
            for i in 0..mutator.root_values_len {
                unsafe { copier.forward_value(mutator.root_values_ptr.add(i), false) };
            }
        }

        if !mutator.external_roots_ptr.is_null() {
            for i in 0..mutator.external_roots_len {
                let entry = unsafe { *mutator.external_roots_ptr.add(i) };
                if entry & ROOT_IS_VALUE == 0 {
                    unsafe { copier.forward_word(entry as *mut usize) };
                } else {
                    unsafe { copier.forward_value((entry & !ROOT_IS_VALUE) as *mut Value, false) };
                }
            }
        }

        if let Some(visit_ext) = mutator.visit_ext_roots {
            struct ExtAdapter<'a>(&'a mut Copier);
            impl RootVisitor for ExtAdapter<'_> {
                unsafe fn visit_word(&mut self, slot: *mut usize) {
                    unsafe { self.0.forward_word(slot) };
                }
                unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool) {
                    unsafe { self.0.forward_value(slot, in_frame) };
                }
            }
            let mut adapter = ExtAdapter(&mut copier);
            unsafe { visit_ext(mutator.ext_ptr, &mut adapter) };
        }
    }

    // 3. Walk optional external root visitors (e.g., suspended scheduler tasks, runtime globals).
    if !roots.extra_visitors.is_empty() {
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
        for &(visitor_fn, ctx) in roots.extra_visitors {
            unsafe { visitor_fn(ctx, &mut adapter) };
        }
    }

    // 3b. Forward any cleanup instances already revived in an earlier pass of
    // `collect_stop_the_world` (when a second copy is needed to grow the semi-space).
    for ci in &mut outcome.cleanup_instances {
        unsafe { copier.forward_word((&raw mut ci.instance).cast::<usize>()) };
    }

    // 4. Cheney breadth-first scan loop over copied to-space objects.
    let mut scan_ptr = to_start;
    while scan_ptr < copier.to_alloc {
        let obj_size = unsafe { copier.scan_object(scan_ptr) };
        debug_assert!(obj_size >= VALUE_ALIGN && obj_size % VALUE_ALIGN == 0);
        scan_ptr += obj_size;
    }

    // 4b. Revive unreachable cleanup-registered `InstanceObject`s (`ClassObject::cleanup.is_some()`)
    // into `to_space` and Cheney-scan their transitive graphs BEFORE sweeping droppable objects.
    // Removing them from `cleanup_instances` guarantees each instance finalizes at most once.
    {
        let mut cleanup_guard = heap.cleanup_instances.lock().unwrap();
        let mut surviving_cleanup = Vec::new();
        let mut dead_cleanups: Vec<(u32, usize)> = Vec::new();
        for old_ptr in cleanup_guard.drain(..) {
            let addr = old_ptr.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    surviving_cleanup.push(unsafe { fwd.cast::<InstanceObject>() });
                } else {
                    let class = unsafe { *old_ptr.as_ref().class() };
                    let real_class = unsafe { resolve_class_ptr(class, from_start, from_end) };
                    let class_ref = unsafe { real_class.as_ref() };
                    if let Some(cleanup_method_index) = *class_ref.cleanup() {
                        dead_cleanups.push((cleanup_method_index, addr));
                    }
                }
            } else {
                surviving_cleanup.push(old_ptr);
            }
        }
        *cleanup_guard = surviving_cleanup;
        drop(cleanup_guard);

        for (cleanup_method_index, addr) in dead_cleanups {
            let new_addr = unsafe { copier.copy_object(addr) };
            let inst_ptr = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(new_addr as *mut ()))
            };
            outcome.cleanup_instances.push(CleanupInstance {
                instance: inst_ptr,
                cleanup_method_index,
            });
        }

        while scan_ptr < copier.to_alloc {
            let obj_size = unsafe { copier.scan_object(scan_ptr) };
            debug_assert!(obj_size >= VALUE_ALIGN && obj_size % VALUE_ALIGN == 0);
            scan_ptr += obj_size;
        }
    }

    // 5. Sweep unified `droppable_objects` list (`String`, `StringSlice`, `Bytes`,
    // `RustInstance`, `HostClosure`, dynamic `Type`): keep forwarded pointers and
    // collect unreachable `from_space` pointers into `dead_droppables` for uniform
    // post-STW `Mut::entomb()` (ZERO drops during STW!).
    let mut live_ext_bytes = 0usize;
    let mut live_owned = 0usize;
    let mut dead_droppables = Vec::new();
    {
        let mut drop_guard = heap.droppable_objects.lock().unwrap();
        let mut surviving = Vec::new();
        let mut sweep_one = |old_ptr: ThinPtr<Object>| {
            let addr = old_ptr.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    account_live_droppable(fwd, &mut live_ext_bytes, &mut live_owned);
                    surviving.push(fwd);
                } else {
                    dead_droppables.push(old_ptr);
                }
            } else {
                account_live_droppable(old_ptr, &mut live_ext_bytes, &mut live_owned);
                surviving.push(old_ptr);
            }
        };
        for old_ptr in drop_guard.drain(..) {
            sweep_one(old_ptr);
        }
        for mutator in roots.mutators {
            if !mutator.local_droppables.is_null() {
                for old_ptr in unsafe { (*mutator.local_droppables).drain(..) } {
                    sweep_one(old_ptr);
                }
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

    // 6. Swap active semi-space.
    // - If unreachable droppable objects exist in `old_space`, keep `old_space`
    //   alive inside `PendingEntombs` so `entomb()` runs safely AFTER STW resumes.
    // - Otherwise, recycle `old_space` directly into `spaces.spare` (releasing
    //   OS physical pages if > 32 MiB).
    let old_space = std::mem::replace(&mut spaces.space, to_space);
    if dead_droppables.is_empty() {
        if old_space.size > LINEAR_GROWTH_THRESHOLD {
            old_space.release_physical_pages();
        }
        spaces.spare = Some(old_space);
    } else {
        outcome.pending_entombs.push(PendingEntombs {
            old_space: Some(old_space),
            dead: dead_droppables,
        });
    }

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

#[inline]
fn account_live_droppable(
    obj: ThinPtr<Object>,
    live_ext_bytes: &mut usize,
    live_owned: &mut usize,
) {
    let layout = unsafe { obj.as_ref() }.layout();
    match layout {
        ObjectLayout::String => {
            #[allow(clippy::cast_possible_truncation)]
            let len = unsafe { obj.cast::<StringObject>().as_ref() }.byte_len as usize;
            *live_ext_bytes = live_ext_bytes.saturating_add(len);
        }
        ObjectLayout::Bytes => {
            #[allow(clippy::cast_possible_truncation)]
            let len = unsafe { obj.cast::<BytesObject>().as_ref() }.len as usize;
            *live_ext_bytes = live_ext_bytes.saturating_add(len);
        }
        ObjectLayout::RustInstance => {
            *live_owned += 1;
        }
        _ => {}
    }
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

    #[inline]
    unsafe fn forward_word(&mut self, slot: *mut usize) {
        let addr = unsafe { *slot };
        if addr == 0 || !self.in_from_space(addr) {
            return;
        }
        let new_addr = unsafe { self.copy_object(addr) };
        unsafe { *slot = new_addr };
    }

    #[inline]
    unsafe fn forward_thin_ptr<T: ?Sized>(&mut self, slot: *mut ThinPtr<T>) {
        unsafe { self.forward_word(slot.cast::<usize>()) };
    }

    #[inline]
    unsafe fn forward_opt_thin_ptr<T: ?Sized>(&mut self, slot: *mut Option<ThinPtr<T>>) {
        unsafe { self.forward_word(slot.cast::<usize>()) };
    }

    unsafe fn forward_value(&mut self, slot: *mut Value, in_frame: bool) {
        let val = unsafe { *slot };

        #[cfg(feature = "checks")]
        {
            assert!(
                !val.header().flags().contains(ValueHeaderFlags::BUSY),
                "GC invariant violation: BUSY flag still set on Value header {:?} during STW GC at {slot:p}",
                val.header()
            );
            if !val.is_object() && !in_frame {
                assert!(
                    !val.is_omitted(),
                    "GC invariant violation: OMITTED value outside stack frame at {slot:p}"
                );
            }
        }
        let _ = in_frame;

        if !val.is_object() {
            return;
        }

        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;

        #[cfg(feature = "checks")]
        assert!(
            addr != 0,
            "GC invariant violation: null payload for object tag {:?} at {slot:p}",
            val.type_tag()
        );
        #[cfg(not(feature = "checks"))]
        if addr == 0 {
            return;
        }

        #[cfg(feature = "checks")]
        {
            let target_ptr =
                unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
            let target_ref = unsafe { target_ptr.as_ref() };
            let real_hdr = if target_ref.layout() == ObjectLayout::Tombstone {
                let fwd = unsafe { target_ptr.cast::<TombstoneObject>().as_ref() }
                    .forward
                    .expect("GC invariant violation: freed Tombstone referenced by live Value");
                unsafe { fwd.as_ref() }.header()
            } else {
                target_ref.header()
            };
            assert!(
                !real_hdr.flags().contains(ObjectHeaderFlags::LOCKED),
                "GC invariant violation: LOCKED flag still set on object header {:?} during Stop-The-World GC at {slot:p}",
                real_hdr.layout
            );
        }

        if !self.in_from_space(addr) {
            return;
        }

        let new_addr = unsafe { self.copy_object(addr) };
        // Preserve the EXACT `ValueHeader` (including open-world `TruncatedTypeTag`
        // `>= 33`, `TAG_TRUNC_CLASS`, `TAG_TRUNC_ENUM`, and `IS_PANIC` flag).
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

    /// Scans one object already residing in `to_space` and returns its byte size.
    unsafe fn scan_object(&mut self, addr: usize) -> usize {
        let obj_ptr =
            unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
        let layout = unsafe { obj_ptr.as_ref() }.layout();
        let size = unsafe { obj_ptr.as_ref() }.size_in_bytes();

        match layout {
            ObjectLayout::Instance => unsafe {
                let prefix = prefix_mut!(addr as *mut u8, InstanceObject);
                self.forward_thin_ptr(&raw mut (*prefix).class);
                let mut inst = obj_ptr.cast::<InstanceObject>().as_mut();
                for slot in inst.slots_mut() {
                    self.forward_value(slot.as_ptr(), false);
                }
            },
            ObjectLayout::RustInstance => unsafe {
                let prefix = prefix_mut!(addr as *mut u8, RustInstanceObject);
                self.forward_thin_ptr(&raw mut (*prefix).class);
                let mut ri = obj_ptr.cast::<RustInstanceObject>().as_mut();
                for slot in ri.slots_mut() {
                    self.forward_thin_ptr(&raw mut *slot);
                }
            },
            ObjectLayout::Array => unsafe {
                let arr = addr as *mut ArrayObject;
                self.forward_thin_ptr(&raw mut (*arr).ty);
                self.forward_thin_ptr(&raw mut (*arr).ptr);

                // Clear dead tail slots `storage.data[arr.len..storage.capacity]` to
                // `Value::NULL` during STW GC so popped elements are never kept alive
                // past this cycle. For the empty sentinel, `capacity == 0`, so `len < cap`
                // is always false and the immutable sentinel is never written.
                let storage = (*arr).ptr;
                #[allow(clippy::cast_possible_truncation)]
                let len = (*arr).len as usize;
                #[allow(clippy::cast_possible_truncation)]
                let cap = *storage.as_ref().capacity() as usize;
                if len < cap {
                    let mut storage_mut = storage.as_mut();
                    for slot in &mut storage_mut.data_mut()[len..cap] {
                        *slot.get_mut() = Value::NULL;
                    }
                }
            },
            ObjectLayout::ArrayStorage => unsafe {
                let mut storage = obj_ptr.cast::<ArrayStorageObject>().as_mut();
                for slot in storage.data_mut() {
                    self.forward_value(slot.as_ptr(), false);
                }
            },
            ObjectLayout::Map => unsafe {
                let map = addr as *mut MapObject;
                self.forward_thin_ptr(&raw mut (*map).key_ty);
                self.forward_thin_ptr(&raw mut (*map).value_ty);
                self.forward_thin_ptr(&raw mut (*map).entries);
                self.forward_opt_thin_ptr(&raw mut (*map).index);
            },
            ObjectLayout::MapEntries => unsafe {
                let mut entries = obj_ptr.cast::<MapEntriesObject>().as_mut();
                for rec in entries.records_mut() {
                    self.forward_value(rec.key.as_ptr(), false);
                    self.forward_value(rec.value.as_ptr(), false);
                }
            },
            ObjectLayout::Cell => unsafe {
                let cell = addr as *mut CellObject;
                self.forward_value((*cell).value.as_ptr(), false);
            },
            ObjectLayout::Future => unsafe {
                let future = addr as *mut FutureObject;
                self.forward_value((*future).value.as_ptr(), false);
                self.forward_opt_thin_ptr(&raw mut (*future).trace);
            },
            ObjectLayout::Closure => unsafe {
                let prefix = prefix_mut!(addr as *mut u8, ClosureObject);
                self.forward_thin_ptr(&raw mut (*prefix).function);
                let func = (*prefix).function;
                let func_ref = func.as_ref();
                #[allow(clippy::cast_possible_truncation)]
                let type_arg_count = func_ref.type_args.len() as usize;
                let capture_count = func_ref.capture_count as usize;
                let mut clo = obj_ptr.cast::<ClosureObject>().as_mut();
                let captures = clo.captures_mut();
                debug_assert_eq!(captures.len(), type_arg_count + capture_count);
                for cap in &mut captures[..type_arg_count] {
                    self.forward_thin_ptr(&raw mut cap.generic);
                }
                for cap in &mut captures[type_arg_count..] {
                    self.forward_thin_ptr(&raw mut cap.cell);
                }
            },
            ObjectLayout::BoundMethod => unsafe {
                let prefix = prefix_mut!(addr as *mut u8, BoundMethodObject);
                self.forward_thin_ptr(&raw mut (*prefix).function);
                self.forward_value(&raw mut (*prefix).receiver, false);
                let mut bm = obj_ptr.cast::<BoundMethodObject>().as_mut();
                for ty_arg in bm.type_args_mut() {
                    self.forward_thin_ptr(&raw mut *ty_arg);
                }
            },
            ObjectLayout::RealizedFunction => unsafe {
                let prefix = prefix_mut!(addr as *mut u8, RealizedFunctionObject);
                self.forward_thin_ptr(&raw mut (*prefix).function);
                let mut rf = obj_ptr.cast::<RealizedFunctionObject>().as_mut();
                for ty_arg in rf.type_args_mut() {
                    self.forward_thin_ptr(&raw mut *ty_arg);
                }
            },
            ObjectLayout::HostClosure => unsafe {
                let prefix = prefix_mut!(addr as *mut u8, HostClosureObject);
                self.forward_thin_ptr(&raw mut (*prefix).return_ty);
                self.forward_thin_ptr(&raw mut (*prefix).throws_ty);
                let mut hc = obj_ptr.cast::<HostClosureObject>().as_mut();
                for param in hc.params_mut() {
                    self.forward_thin_ptr(&raw mut *param);
                }
            },
            ObjectLayout::Tuple => unsafe {
                let mut tup = obj_ptr.cast::<TupleObject>().as_mut();
                for slot in tup.data_mut() {
                    self.forward_thin_ptr(&raw mut slot.ty);
                    self.forward_value(&raw mut slot.value, false);
                }
            },
            ObjectLayout::EnumVariant => unsafe {
                let ev = addr as *mut EnumVariantObject;
                self.forward_thin_ptr(&raw mut (*ev).owner);
            },
            // Pointer-free semi-space leaves and arena-resident metadata objects.
            ObjectLayout::SmolString
            | ObjectLayout::String
            | ObjectLayout::StringSlice
            | ObjectLayout::Bytes
            | ObjectLayout::BigInt
            | ObjectLayout::MapIndex
            | ObjectLayout::Type
            | ObjectLayout::RawFunction
            | ObjectLayout::Class
            | ObjectLayout::Enum
            | ObjectLayout::Interface
            | ObjectLayout::ImplRule
            | ObjectLayout::ImplRuleTable
            | ObjectLayout::Package => {}
            ObjectLayout::Tombstone => {
                let hdr = unsafe { &*(addr as *const ObjectHeader) };
                panic!(
                    "GC scan encountered Tombstone in to-space at {addr:#x} (header layout={:?})",
                    hdr.layout
                );
            }
        }

        size
    }
}
