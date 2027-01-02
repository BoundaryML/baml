//! Stop-The-World Generational Immix (`GenImmix`) + Large Object Space (LOS) +
//! 512-byte Conditional Card Table collector built on `bex2_heap_types`:
//!
//! - **Minor GC (`GcMode::Minor`)**: Age-Mark Semi-Space Nursery Cheney copy +
//!   512B dirty-card scanning over Old-Gen `scan_blocks` & LOS + promotion of
//!   aged survivors (`addr < age_mark`) into Immix `scan_blocks`/`noscan_blocks`
//!   + young-only `droppable_objects` & `drop_hook_instances` sweep.
//! - **Major GC (`GcMode::Major`)**: Promotes Nursery survivors into Immix,
//!   marks all reachable Old-Gen & LOS objects into side bitmaps (`mark_bitmap`,
//!   exact `line_mark_table[first..=last]`), runs optional bounded opportunistic
//!   defragmentation of sparse Swiss-cheese blocks (`< 25%` live, capped at
//!   4 MiB) using `TombstoneObject::forward`, sweeps `old_droppables` & LOS,
//!   and releases empty blocks/LOS pages back to the OS via `madvise`.
//! - **`--features gc_verifier`**: Full-heap Card-Table Verifier before Minor
//!   GC, Bitmap/Line-Mark Verifier after Major GC, and `0xDE` dead-memory poisoning.

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(feature = "checks")]
use bex2_heap_types::ValueHeaderFlags;
use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, BigIntObject, BoundMethodObject, BytesObject, CellObject,
    ClassObject, ClosureObject, EnumVariantObject, FutureFlags, FutureObject, HostClosureObject,
    ImplRuleTableObject, InstanceObject, MapEntriesObject, MapEntry, MapIndexObject, MapObject,
    Object, ObjectHeader, ObjectHeaderFlags, ObjectLayout, RealizedFunctionObject,
    RustInstanceData, RustInstanceObject, SlotRefObject, SmallStringObject, StringObject,
    StringSliceObject, ThinArc, ThinPtr, TombstoneObject, TupleObject, TypeObject, Value,
    write_header,
};

#[cfg(feature = "gc_verifier")]
use crate::large_object_space::LargeObjectSpace;
use crate::{
    card_table::CARD_SIZE,
    heap::{Heap, is_noscan_layout},
    immix::{BlockState, DEFRAG_BUDGET_BYTES, DEFRAG_LIVE_THRESHOLD, IMMIX_BLOCK_SIZE},
    layout::{
        ARRAY_STORAGE_DATA_OFFSET, INSTANCE_SLOTS_OFFSET, MAP_ENTRIES_RECORDS_OFFSET,
        TUPLE_DATA_OFFSET, VALUE_ALIGN, WORD_SIZE, prefix_mut,
    },
    proofs::StwGuard,
    stack_maps::{AnchorSegment, ROOT_IS_VALUE, STACK_MAP_VALUE, StackMaps},
};

const _: () = assert!(std::mem::size_of::<Option<ThinPtr<Object>>>() == WORD_SIZE);

fn gc_stats_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| crate::clock::env_flag("BAML_GC_STATS"))
}

/// Returns `true` when the Drop Sanitizer (`verify-drops`) is active.
///
/// Always `true` when compiled with `--features verify-drops`; in debug builds
/// without that feature, enabled at runtime via `BAML_VERIFY_DROPS=1`.
#[inline]
pub fn verify_drops_enabled() -> bool {
    #[cfg(feature = "verify-drops")]
    {
        true
    }
    #[cfg(not(feature = "verify-drops"))]
    {
        #[cfg(debug_assertions)]
        {
            static ENABLED: OnceLock<bool> = OnceLock::new();
            *ENABLED.get_or_init(|| std::env::var_os("BAML_VERIFY_DROPS").is_some_and(|v| v == "1"))
        }
        #[cfg(not(debug_assertions))]
        {
            false
        }
    }
}

/// Requested Stop-The-World collection scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GcMode {
    /// Collect Nursery (and automatically escalate to Major if Old-Gen/LOS
    /// allocation delta exceeds `major_gc_trigger`).
    Minor,
    /// Force a full Major GC across Nursery, Old-Gen Immix, and LOS.
    Major,
}

pub use bex2_heap_types::RootVisitor;

/// Optional callback invoked during Stop-The-World GC to trace additional roots
/// outside registered [`crate::Mutator`]s (e.g., runtime globals).
pub type ExtraRootVisitorFn = unsafe fn(context: *const c_void, visitor: &mut dyn RootVisitor);

/// Like [`ExtraRootVisitorFn`], additionally receiving the coordinator's live
/// [`StackMaps`] table (including dynamically grafted native scion stack maps)
/// so suspended task stacks can be traced with the exact same table as running workers.
pub type ExtraStackMapRootVisitorFn =
    unsafe fn(context: *const c_void, stack_maps: &StackMaps, visitor: &mut dyn RootVisitor);

/// Weak root visitor callback invoked during Stop-The-World GC **after** strong
/// tracing/evacuation completes. Each visited `*mut Value` slot is forwarded if
/// its target survived or cleared to `Value::NULL` if its target was collected.
pub type ExtraWeakRootVisitorFn =
    unsafe fn(context: *const c_void, visit: &mut dyn FnMut(*mut Value));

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
    pub extra_stack_map_visitors: &'a [(ExtraStackMapRootVisitorFn, *const c_void)],
    pub extra_weak_visitors: &'a [(ExtraWeakRootVisitorFn, *const c_void)],
}

/// Compile-time verification that every non-droppable GC-managed layout has
/// `!needs_drop::<T>()`, every droppable GC-managed layout has `needs_drop::<T>()`,
/// and unsized GC-managed droppable objects have non-droppable tails so extracting
/// their prefix droppable field extracts 100% of their Rust ownership.
const _: () = {
    assert!(!std::mem::needs_drop::<TombstoneObject>());
    assert!(!std::mem::needs_drop::<InstanceObject>());
    assert!(!std::mem::needs_drop::<ArrayObject>());
    assert!(!std::mem::needs_drop::<ArrayStorageObject>());
    assert!(!std::mem::needs_drop::<MapObject>());
    assert!(!std::mem::needs_drop::<MapEntriesObject>());
    assert!(!std::mem::needs_drop::<MapIndexObject>());
    assert!(!std::mem::needs_drop::<SmallStringObject>());
    assert!(!std::mem::needs_drop::<RealizedFunctionObject>());
    assert!(!std::mem::needs_drop::<ClosureObject>());
    assert!(!std::mem::needs_drop::<BoundMethodObject>());
    assert!(!std::mem::needs_drop::<CellObject>());
    assert!(!std::mem::needs_drop::<SlotRefObject>());
    assert!(!std::mem::needs_drop::<FutureObject>());
    assert!(!std::mem::needs_drop::<BigIntObject>());
    assert!(!std::mem::needs_drop::<TupleObject>());
    assert!(!std::mem::needs_drop::<ImplRuleTableObject>());

    assert!(std::mem::needs_drop::<StringObject>());
    assert!(std::mem::needs_drop::<StringSliceObject>());
    assert!(std::mem::needs_drop::<BytesObject>());
    assert!(std::mem::needs_drop::<TypeObject>());
    assert!(std::mem::needs_drop::<RustInstanceObject>());
    assert!(std::mem::needs_drop::<HostClosureObject>());

    // Unsized GC-managed droppable objects (`RustInstanceObject`, `HostClosureObject`)
    // carry `[ThinPtr<TypeObject>]` tails which own nothing.
    assert!(!std::mem::needs_drop::<ThinPtr<TypeObject>>());
};

/// Owned Rust resource extracted out of a dead GC heap object during Stop-The-World
/// sweeping without executing any `Drop::drop` inside the STW pause.
///
/// Dropped post-STW inside `Mutator::in_native` by [`PendingEntombs::entomb_all`],
/// allowing the dead object's Nursery slot, Immix block, or LOS extent to be
/// reclaimed immediately during STW.
struct WatchedCallback {
    func: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
}

// SAFETY: Embedder callbacks run once after STW resumes with owned `data`.
unsafe impl Send for WatchedCallback {}

impl Drop for WatchedCallback {
    fn drop(&mut self) {
        // SAFETY: Embedder callback contract from `Heap::watch_future`.
        unsafe { (self.func)(self.data) };
    }
}

#[allow(dead_code)]
enum DeferredDrop {
    String(StringObject),
    StringSlice(StringSliceObject),
    Bytes(BytesObject),
    BytesArc(ThinArc<[u8]>),
    Type(TypeObject),
    RustInstance(RustInstanceData),
    HostClosureHandle(ThinArc<()>),
    WatchedFuture(WatchedCallback),
}

// SAFETY: Every variant holds thread-safe owned resources (`SharedStr`/`ThinArc`,
// `RealizedTy<TypeHead>`, `RustInstanceData`) dropped after STW resumes.
unsafe impl Send for DeferredDrop {}

impl DeferredDrop {
    fn runs_user_code(&self) -> bool {
        let vtable = match self {
            Self::RustInstance(data) => data.vtable(),
            _ => None,
        };
        vtable.is_some_and(|vtable| vtable.drops_user_code)
    }
}

/// Dead structs of users, whose `Drop` runs between two turns of a task. Then no
/// function on that thread can hold a lock that it waits for.
#[derive(Default)]
pub struct UserDrops {
    waiting: Mutex<Vec<DeferredDrop>>,
    has_waiting: AtomicBool,
    running: Mutex<()>,
}

impl UserDrops {
    fn add(&self, drops: Vec<DeferredDrop>) {
        if !drops.is_empty() {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            waiting.extend(drops);
            self.has_waiting.store(true, Ordering::Release);
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        !self.has_waiting.load(Ordering::Acquire)
    }

    /// Runs them, unless another worker does that already. The caller has to be
    /// [`in_native`](crate::Mutator::in_native).
    pub fn run(&self) {
        if let Ok(turn) = self.running.try_lock() {
            self.run_all(&turn);
        }
    }

    /// Runs them, and waits for those that another worker runs.
    pub fn finish(&self) {
        self.run_all(&self.running.lock().unwrap_or_else(PoisonError::into_inner));
    }

    fn run_all(&self, _turn: &MutexGuard<'_, ()>) {
        while !self.is_empty() {
            let drops = {
                let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
                self.has_waiting.store(false, Ordering::Release);
                std::mem::take(&mut *waiting)
            };
            drop(drops);
        }
    }
}

/// Overwrites the first 16 bytes of a dead heap object with a freed
/// [`TombstoneObject`] (`header = Tombstone`, `reserved = [0; 6]`, `forward = None`).
#[inline]
unsafe fn write_freed_tombstone(raw: *mut u8) {
    // SAFETY: every heap object is 16-byte aligned and >= `size_of::<TombstoneObject>()`.
    unsafe {
        ptr::write_bytes(raw, 0, std::mem::size_of::<TombstoneObject>());
        write_header(raw, ObjectLayout::Tombstone);
    }
}

/// Moves owned Rust resources out of dead heap object `obj` into a [`DeferredDrop`]
/// and immediately overwrites `obj` with a freed [`TombstoneObject`].
///
/// **Invariant**: Executes ZERO `Drop::drop` calls during STW and exhaustively
/// matches every [`ObjectLayout`] variant (no wildcard arm) so adding a new
/// droppable layout cannot be silently forgotten.
///
/// # Safety
/// Must be called exclusively under [`StwGuard`] on an unreachable heap object
/// that has NOT been forwarded and has not already been extracted.
unsafe fn extract_deferred_drop(obj: ThinPtr<Object>) -> Option<DeferredDrop> {
    let layout = unsafe { obj.as_ref() }.layout();
    let raw = obj.addr().as_ptr().cast::<u8>();
    match layout {
        ObjectLayout::String => {
            let v = unsafe { ptr::read(raw.cast::<StringObject>()) };
            unsafe { write_freed_tombstone(raw) };
            v.text.is_some().then_some(DeferredDrop::String(v))
        }
        ObjectLayout::StringSlice => {
            let v = unsafe { ptr::read(raw.cast::<StringSliceObject>()) };
            unsafe { write_freed_tombstone(raw) };
            v.text.is_some().then_some(DeferredDrop::StringSlice(v))
        }
        ObjectLayout::Bytes => {
            let v = unsafe { ptr::read(raw.cast::<BytesObject>()) };
            unsafe { write_freed_tombstone(raw) };
            if v.len > 0 {
                Some(DeferredDrop::Bytes(v))
            } else {
                std::mem::forget(v);
                None
            }
        }
        ObjectLayout::Type => {
            let v = unsafe { ptr::read(raw.cast::<TypeObject>()) };
            unsafe { write_freed_tombstone(raw) };
            Some(DeferredDrop::Type(v))
        }
        ObjectLayout::RustInstance => {
            let prefix = prefix_mut!(raw, RustInstanceObject);
            let data =
                unsafe { std::mem::replace(&mut (*prefix).payload, RustInstanceData::EMPTY) };
            unsafe { write_freed_tombstone(raw) };
            Some(DeferredDrop::RustInstance(data))
        }
        ObjectLayout::HostClosure => {
            let prefix = prefix_mut!(raw, HostClosureObject);
            let handle = unsafe { ptr::read(&raw const (*prefix).handle) };
            unsafe { write_freed_tombstone(raw) };
            Some(DeferredDrop::HostClosureHandle(handle))
        }
        ObjectLayout::Tombstone
        | ObjectLayout::Instance
        | ObjectLayout::Array
        | ObjectLayout::ArrayStorage
        | ObjectLayout::Map
        | ObjectLayout::MapEntries
        | ObjectLayout::MapIndex
        | ObjectLayout::SmallString
        | ObjectLayout::RealizedFunction
        | ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::Cell
        | ObjectLayout::SlotRef
        | ObjectLayout::Future
        | ObjectLayout::BigInt
        | ObjectLayout::Tuple
        | ObjectLayout::ImplRuleTable => None,
        ObjectLayout::RawFunction
        | ObjectLayout::EnumVariant
        | ObjectLayout::Class
        | ObjectLayout::Enum
        | ObjectLayout::Interface
        | ObjectLayout::ImplRule
        | ObjectLayout::Package
        | ObjectLayout::TypeAlias => {
            unreachable!(
                "arena-only layout {layout:?} must never be registered as a GC-managed droppable"
            )
        }
    }
}

/// Batch of owned Rust resources extracted from unreachable droppable objects
/// during STW so their `Drop::drop` runs strictly **after** STW resumes inside
/// `Mutator::in_native`, without pinning any Nursery slot, Immix block, or LOS extent.
pub struct PendingEntombs {
    drops: Vec<DeferredDrop>,
}

unsafe impl Send for PendingEntombs {}

impl PendingEntombs {
    #[inline]
    pub fn len(&self) -> usize {
        self.drops.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.drops.is_empty()
    }

    /// Drops every extracted dead resource outside the STW pause, except those
    /// that have to wait in [`Heap::user_drops`].
    pub fn entomb_all(self, heap: &Heap) {
        let (user, others): (Vec<_>, Vec<_>) = self
            .drops
            .into_iter()
            .partition(DeferredDrop::runs_user_code);
        heap.user_drops.add(user);
        drop(others);
    }
}

/// Result of [`collect_stop_the_world_with_mode`], consumed **after** resuming mutators.
pub struct CollectOutcome {
    pub pending_entombs: Vec<PendingEntombs>,
    pub revived_drop_hook_count: usize,
    pub live_bytes: usize,
    pub is_major: bool,
    pub promoted_bytes: usize,
    pub old_live_bytes: usize,
    pub old_committed_bytes: usize,
    pub large_object_live_bytes: usize,
    pub dirty_cards_scanned: usize,
    pub defrag_blocks_evacuated: usize,
    /// `true` when Minor GC kept aged Nursery survivors in `to-space` because
    /// Old-Gen had no remaining budget before sweeping dead LOS/Old-Gen chunks.
    deferred_promotion: bool,
    pub pause_ns: u64,
    /// Optional preformatted `BAML_GC_STATS=1` line printed strictly **post-STW**
    /// (inside `in_native`) so `Stderr::lock()` can never deadlock stopped peers.
    pub stats_line: Option<String>,
}

impl CollectOutcome {
    pub fn freed_droppable_count(&self) -> usize {
        self.pending_entombs.iter().map(PendingEntombs::len).sum()
    }

    pub fn run_post_stw_entombs(&mut self, heap: &Heap) {
        for batch in self.pending_entombs.drain(..) {
            batch.entomb_all(heap);
        }
    }

    /// Prints and consumes the formatted `BAML_GC_STATS=1` summary line outside STW.
    pub fn print_stats_line(&mut self) {
        if let Some(line) = self.stats_line.take() {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("{line}");
            }
        }
    }
}

/// Computes the exact 16-byte-aligned byte size of any live heap object at `addr`.
#[inline]
pub unsafe fn object_byte_size(addr: usize) -> usize {
    let ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    unsafe { ptr.as_ref() }.size_in_bytes()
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

/// Runs a Stop-The-World `GenImmix` collection (`GcMode::Minor` or `GcMode::Major`)
/// statically gated by [`StwGuard`].
pub fn collect_stop_the_world_with_mode(
    heap: &Heap,
    stw: &mut StwGuard<'_>,
    roots: &StopTheWorldRoots<'_>,
    needed: usize,
    mode: GcMode,
) -> CollectOutcome {
    let clock = crate::clock::capture_clock();
    let t0 = clock.now();

    let mut outcome = match mode {
        GcMode::Minor => {
            let minor_out = collect_minor_stw(heap, stw, roots, needed);
            if minor_out.deferred_promotion || heap.should_run_major_after_minor(stw) {
                let mut major_out = collect_major_stw(heap, stw, roots, needed, minor_out);
                major_out.is_major = true;
                major_out
            } else {
                minor_out
            }
        }
        GcMode::Major => {
            let empty = CollectOutcome {
                pending_entombs: Vec::new(),
                revived_drop_hook_count: 0,
                live_bytes: 0,
                is_major: true,
                promoted_bytes: 0,
                old_live_bytes: 0,
                old_committed_bytes: 0,
                large_object_live_bytes: 0,
                dirty_cards_scanned: 0,
                defrag_blocks_evacuated: 0,
                deferred_promotion: false,
                pause_ns: 0,
                stats_line: None,
            };
            collect_major_stw(heap, stw, roots, needed, empty)
        }
    };

    let pause_ns = match (t0, clock.now()) {
        (Some(start), Some(end)) => end.saturating_sub(start),
        _ => 0,
    };
    outcome.pause_ns = pause_ns;

    if gc_stats_enabled() {
        let kind = if outcome.is_major { "MAJOR" } else { "minor" };
        let gc_num = heap.collections();
        let dead_drop = outcome.freed_droppable_count();
        let ext_live = heap.external_bytes_live.load(Ordering::Relaxed);
        #[allow(clippy::cast_precision_loss)]
        {
            outcome.stats_line = Some(format!(
                "[bex2-gc #{gc_num} {kind}] live={:.2}M (old={:.2}M/{:.2}M los={:.2}M) promoted={:.2}M cards={} defrag_blks={} ext_live={:.2}M dead_drop={dead_drop} pause={:.2}ms",
                outcome.live_bytes as f64 / 1_048_576.0,
                outcome.old_live_bytes as f64 / 1_048_576.0,
                outcome.old_committed_bytes as f64 / 1_048_576.0,
                outcome.large_object_live_bytes as f64 / 1_048_576.0,
                outcome.promoted_bytes as f64 / 1_048_576.0,
                outcome.dirty_cards_scanned,
                outcome.defrag_blocks_evacuated,
                ext_live as f64 / 1_048_576.0,
                pause_ns as f64 / 1_000_000.0,
            ));
        }
    }

    outcome
}

// ============================================================================
// Root Walking Helper (Shared by Minor GC, Major GC, and Defrag Fixup)
// ============================================================================

/// Walks one contiguous chain of compiled BAML frames from `(sp, pc, fp)` up to
/// `stop_fp`, visiting every GC root slot recorded in `stack_maps` (`NB-119`).
pub unsafe fn walk_compiled_segment(
    stack_maps: &StackMaps,
    mut sp: usize,
    mut pc: usize,
    mut fp: usize,
    stop_fp: usize,
    visitor: &mut dyn RootVisitor,
) {
    if fp == 0 {
        return;
    }
    while fp != 0 && fp != stop_fp {
        if let Some(entries) = stack_maps.slots(pc) {
            for &entry in entries {
                let entry = entry as usize;
                if entry & STACK_MAP_VALUE == 0 {
                    unsafe { visitor.visit_word((sp + entry) as *mut usize) };
                } else {
                    unsafe {
                        visitor.visit_value((sp + (entry & !STACK_MAP_VALUE)) as *mut Value, true);
                    }
                }
            }
        }
        sp = fp + 2 * WORD_SIZE;
        pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
        fp = unsafe { *(fp as *const usize) };
    }
}

#[cfg(not(stackless))]
unsafe fn walk_stack_with(
    maps: &StackMaps,
    anchor_head: *const AnchorSegment,
    visitor: &mut dyn RootVisitor,
) {
    let mut seg = anchor_head;
    while !seg.is_null() {
        let (stop_fp, sp, pc, fp) = unsafe {
            (
                (*seg).stop_fp.get(),
                (*seg).anchor_sp.get(),
                (*seg).anchor_pc.get(),
                (*seg).anchor_fp.get(),
            )
        };
        unsafe { walk_compiled_segment(maps, sp, pc, fp, stop_fp, visitor) };
        seg = unsafe { (*seg).prev.get().cast_const() };
    }
}

#[cfg(feature = "checks")]
thread_local! {
    static GC_ROOT_ORIGIN: std::cell::Cell<&'static str> = const { std::cell::Cell::new("unknown") };
}

#[cfg(feature = "checks")]
#[inline]
fn set_gc_root_origin(origin: &'static str) {
    GC_ROOT_ORIGIN.with(|c| c.set(origin));
}

#[cfg(not(feature = "checks"))]
#[inline]
fn set_gc_root_origin(_origin: &'static str) {}

fn walk_all_roots(heap: &Heap, roots: &StopTheWorldRoots<'_>, visitor: &mut dyn RootVisitor) {
    // 1. Registered `PackageArena` roots (`PackageObject::global_consts`).
    set_gc_root_origin("package_arena_global_consts");
    {
        let arenas_guard = heap.arenas.lock().unwrap();
        for entry in arenas_guard.iter() {
            let arena_ref = unsafe { entry.arena.as_ref().get() };
            // The contents are cells, so a pointer into them may be written through.
            let contents = arena_ref.contents.as_ptr().cast::<u8>().cast_mut();
            for &pkg_ptr in &entry.packages {
                let pkg_ref = unsafe { pkg_ptr.as_ref() };
                if let Some(consts) = pkg_ref.global_consts.entries(arena_ref) {
                    for MapEntry { value: val_ref, .. } in consts {
                        let val_addr = (&raw const *val_ref) as usize;
                        let val_ptr = contents.with_addr(val_addr).cast::<Value>();
                        unsafe { visitor.visit_value(val_ptr, false) };
                    }
                }
            }
        }
    }

    // 2. Every registered Mutator's stack anchors, root_values, external_roots, and Ext roots.
    for mutator in roots.mutators {
        set_gc_root_origin("mutator_stack");
        #[cfg(not(stackless))]
        unsafe {
            walk_stack_with(roots.stack_maps, mutator.anchor_head, visitor);
        }
        #[cfg(stackless)]
        if let Some(running_stack) = crate::frames::running_stack_fn() {
            unsafe {
                let stack = running_stack(mutator.ext_ptr);
                crate::frames::walk_frame_stack(stack.top_fp, stack.stack_base, visitor);
            }
        }

        set_gc_root_origin("mutator_root_values");
        if !mutator.root_values_ptr.is_null() {
            for i in 0..mutator.root_values_len {
                unsafe { visitor.visit_value(mutator.root_values_ptr.add(i), false) };
            }
        }

        set_gc_root_origin("mutator_external_roots");
        if !mutator.external_roots_ptr.is_null() {
            for i in 0..mutator.external_roots_len {
                let entry = unsafe { *mutator.external_roots_ptr.add(i) };
                if entry & ROOT_IS_VALUE == 0 {
                    unsafe { visitor.visit_word(entry as *mut usize) };
                } else {
                    unsafe { visitor.visit_value((entry & !ROOT_IS_VALUE) as *mut Value, false) };
                }
            }
        }

        set_gc_root_origin("mutator_ext_roots");
        if let Some(visit_ext) = mutator.visit_ext_roots {
            unsafe { visit_ext(mutator.ext_ptr, visitor) };
        }
    }

    // 3. Optional external root visitors (Runtime globals, Scheduler suspended tasks).
    set_gc_root_origin("extra_visitor");
    for &(visitor_fn, ctx) in roots.extra_visitors {
        unsafe { visitor_fn(ctx, visitor) };
    }
    for &(visitor_fn, ctx) in roots.extra_stack_map_visitors {
        unsafe { visitor_fn(ctx, roots.stack_maps, visitor) };
    }

    // 4. Queued pending finalizers awaiting execution on `run_finalizer_queue`
    //    (covers Minor copying, Major marking/promotion, AND Immix DefragFixup).
    set_gc_root_origin("finalizer_queue");
    {
        let mut fq = heap
            .finalizer_queue
            .inner
            .try_lock()
            .expect("STW GC: finalizer_queue.inner held across safepoint / IN_NATIVE");
        for item in fq.iter_mut() {
            unsafe { visitor.visit_word((&raw mut item.instance).cast::<usize>()) };
        }
    }

    // 5. Heap-owned strong GC root table (`GcRootTable`).
    set_gc_root_origin("gc_root_table");
    heap.roots.visit_roots(visitor);

    set_gc_root_origin("none");
}

// ============================================================================
// Object Slot Scanning (Whole Object & Card-Range Clipped)
// ============================================================================

/// Pointer slot yielded by [`scan_object_slots`].
#[derive(Clone, Copy)]
enum SlotRef {
    Word(*mut usize),
    Value(*mut Value),
}

/// If the live heap object at `addr` is a [`RustInstanceObject`] whose vtable
/// provides `traced`, invokes `visit_roots` during STW GC to trace any
/// GC-managed [`Value`]s owned inside the Rust payload (e.g., `baml.sync.Channel<T>`).
/// When `promote_to_old_gen` is `Some(heap)` with `register_cycles`, marks the
/// payload as Old-Gen and (for Minor GC promotions) registers it in `heap.dirty_traced_payloads`.
#[inline]
unsafe fn visit_rust_instance_payload(
    addr: usize,
    visitor: &mut dyn RootVisitor,
    promote_to_old_gen: Option<(&Heap, u8)>,
) {
    let obj_ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    if unsafe { obj_ptr.as_ref() }.layout() == ObjectLayout::RustInstance {
        let ri = unsafe { obj_ptr.cast::<RustInstanceObject>().as_ref() };
        let payload = ri.payload();
        if let Some(vt) = payload.vtable()
            && let Some(traced) = vt.traced
            && !payload.data().is_null()
        {
            unsafe { (traced.visit_roots)(payload.data(), visitor) };
            if let Some((heap, cycles)) = promote_to_old_gen
                && let Some(weak) =
                    unsafe { (traced.on_promote_to_old_gen)(payload.data(), cycles) }
            {
                heap.dirty_traced_payloads
                    .try_lock()
                    .expect("STW GC: dirty_traced_payloads held across safepoint")
                    .push(weak);
            }
        }
    }
}

/// Scans all pointer slots of the live heap object at `addr` that overlap
/// `[range_start, range_end)` (pass `(0, usize::MAX)` to scan the whole object).
///
/// For `ArrayObject`, also clears dead tail slots `storage.data[arr.len..cap]`
/// to `Value::NULL` safely during STW GC.
unsafe fn scan_object_slots(
    addr: usize,
    range_start: usize,
    range_end: usize,
    clear_array_tails: bool,
    mut on_slot: impl FnMut(SlotRef),
) -> usize {
    let obj_ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    let layout = unsafe { obj_ptr.as_ref() }.layout();
    let size = unsafe { obj_ptr.as_ref() }.size_in_bytes();

    match layout {
        ObjectLayout::Instance => unsafe {
            let prefix = prefix_mut!(addr as *mut u8, InstanceObject);
            let class_slot = (&raw mut (*prefix).class).cast::<usize>();
            if (class_slot as usize) >= range_start && (class_slot as usize) < range_end {
                on_slot(SlotRef::Word(class_slot));
            }
            let mut inst = obj_ptr.cast::<InstanceObject>().as_mut();
            let slots = inst.slots_mut();
            let slots_start = addr + INSTANCE_SLOTS_OFFSET;
            let len = slots.len();
            let first = range_start.saturating_sub(slots_start) / 16;
            let last = if range_end == usize::MAX {
                len
            } else {
                range_end.saturating_sub(slots_start).div_ceil(16).min(len)
            };
            if first < last {
                for slot in &mut slots[first..last] {
                    on_slot(SlotRef::Value(slot.as_ptr()));
                }
            }
        },
        ObjectLayout::RustInstance => unsafe {
            let prefix = prefix_mut!(addr as *mut u8, RustInstanceObject);
            on_slot(SlotRef::Word((&raw mut (*prefix).class).cast::<usize>()));
            let mut ri = obj_ptr.cast::<RustInstanceObject>().as_mut();
            for slot in ri.slots_mut() {
                on_slot(SlotRef::Word((&raw mut *slot).cast::<usize>()));
            }
        },
        ObjectLayout::Array => unsafe {
            let arr = addr as *mut ArrayObject;
            on_slot(SlotRef::Word((&raw mut (*arr).ty).cast::<usize>()));
            on_slot(SlotRef::Word((&raw mut (*arr).ptr).cast::<usize>()));
            if clear_array_tails {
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
            }
        },
        ObjectLayout::ArrayStorage => unsafe {
            let mut storage = obj_ptr.cast::<ArrayStorageObject>().as_mut();
            let data = storage.data_mut();
            let data_start = addr + ARRAY_STORAGE_DATA_OFFSET;
            let len = data.len();
            let first = range_start.saturating_sub(data_start) / 16;
            let last = if range_end == usize::MAX {
                len
            } else {
                range_end.saturating_sub(data_start).div_ceil(16).min(len)
            };
            if first < last {
                for slot in &mut data[first..last] {
                    on_slot(SlotRef::Value(slot.as_ptr()));
                }
            }
        },
        ObjectLayout::Map => unsafe {
            let map = addr as *mut MapObject;
            on_slot(SlotRef::Word((&raw mut (*map).key_ty).cast::<usize>()));
            on_slot(SlotRef::Word((&raw mut (*map).value_ty).cast::<usize>()));
            on_slot(SlotRef::Word((&raw mut (*map).entries).cast::<usize>()));
            on_slot(SlotRef::Word((&raw mut (*map).index).cast::<usize>()));
        },
        ObjectLayout::MapEntries => unsafe {
            let mut entries = obj_ptr.cast::<MapEntriesObject>().as_mut();
            let recs = entries.records_mut();
            let rec_start = addr + MAP_ENTRIES_RECORDS_OFFSET;
            let len = recs.len();
            let first = range_start.saturating_sub(rec_start) / 32;
            let last = if range_end == usize::MAX {
                len
            } else {
                range_end.saturating_sub(rec_start).div_ceil(32).min(len)
            };
            if first < last {
                for rec in &mut recs[first..last] {
                    on_slot(SlotRef::Value(rec.key.as_ptr()));
                    on_slot(SlotRef::Value(rec.value.as_ptr()));
                }
            }
        },
        ObjectLayout::Cell => unsafe {
            let cell = addr as *mut CellObject;
            on_slot(SlotRef::Value((*cell).value.as_ptr()));
        },
        ObjectLayout::SlotRef => unsafe {
            let sr = addr as *mut SlotRefObject;
            on_slot(SlotRef::Value((*sr).base.as_ptr()));
            on_slot(SlotRef::Value((*sr).key.as_ptr()));
        },
        ObjectLayout::Future => unsafe {
            let future = addr as *mut FutureObject;
            on_slot(SlotRef::Value((*future).value.as_ptr()));
            on_slot(SlotRef::Word((&raw mut (*future).trace).cast::<usize>()));
            on_slot(SlotRef::Word((&raw mut (*future).ty).cast::<usize>()));
        },
        ObjectLayout::Closure => unsafe {
            let prefix = prefix_mut!(addr as *mut u8, ClosureObject);
            on_slot(SlotRef::Word((&raw mut (*prefix).function).cast::<usize>()));
            let func = (*prefix).function;
            let func_ref = func.as_ref();
            #[allow(clippy::cast_possible_truncation)]
            let type_arg_count = func_ref.type_args.len() as usize;
            let capture_count = func_ref.capture_count as usize;
            let mut clo = obj_ptr.cast::<ClosureObject>().as_mut();
            let captures = clo.captures_mut();
            debug_assert_eq!(captures.len(), type_arg_count + capture_count);
            for cap in &mut captures[..type_arg_count] {
                on_slot(SlotRef::Word((&raw mut cap.generic).cast::<usize>()));
            }
            for cap in &mut captures[type_arg_count..] {
                on_slot(SlotRef::Word((&raw mut cap.cell).cast::<usize>()));
            }
        },
        ObjectLayout::BoundMethod => unsafe {
            let prefix = prefix_mut!(addr as *mut u8, BoundMethodObject);
            on_slot(SlotRef::Word((&raw mut (*prefix).function).cast::<usize>()));
            on_slot(SlotRef::Value(&raw mut (*prefix).receiver));
            let mut bm = obj_ptr.cast::<BoundMethodObject>().as_mut();
            for ty_arg in bm.type_args_mut() {
                on_slot(SlotRef::Word((&raw mut *ty_arg).cast::<usize>()));
            }
        },
        ObjectLayout::RealizedFunction => unsafe {
            let prefix = prefix_mut!(addr as *mut u8, RealizedFunctionObject);
            on_slot(SlotRef::Word((&raw mut (*prefix).function).cast::<usize>()));
            let mut rf = obj_ptr.cast::<RealizedFunctionObject>().as_mut();
            for ty_arg in rf.type_args_mut() {
                on_slot(SlotRef::Word((&raw mut *ty_arg).cast::<usize>()));
            }
        },
        ObjectLayout::HostClosure => unsafe {
            let prefix = prefix_mut!(addr as *mut u8, HostClosureObject);
            on_slot(SlotRef::Word(
                (&raw mut (*prefix).return_ty).cast::<usize>(),
            ));
            on_slot(SlotRef::Word(
                (&raw mut (*prefix).throws_ty).cast::<usize>(),
            ));
            let mut hc = obj_ptr.cast::<HostClosureObject>().as_mut();
            for param in hc.params_mut() {
                on_slot(SlotRef::Word((&raw mut *param).cast::<usize>()));
            }
        },
        ObjectLayout::Tuple => unsafe {
            let mut tup = obj_ptr.cast::<TupleObject>().as_mut();
            let data = tup.data_mut();
            let data_start = addr + TUPLE_DATA_OFFSET;
            let len = data.len();
            let first = range_start.saturating_sub(data_start) / 32;
            let last = if range_end == usize::MAX {
                len
            } else {
                range_end.saturating_sub(data_start).div_ceil(32).min(len)
            };
            if first < last {
                for slot in &mut data[first..last] {
                    on_slot(SlotRef::Word((&raw mut slot.ty).cast::<usize>()));
                    on_slot(SlotRef::Value(&raw mut slot.value));
                }
            }
        },
        ObjectLayout::EnumVariant => unsafe {
            let ev = addr as *mut EnumVariantObject;
            on_slot(SlotRef::Word((&raw mut (*ev).owner).cast::<usize>()));
        },
        ObjectLayout::SmallString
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
        | ObjectLayout::Package
        | ObjectLayout::TypeAlias => {}
        ObjectLayout::Tombstone => {
            let hdr = unsafe { &*(addr as *const ObjectHeader) };
            panic!(
                "GC scan encountered Tombstone at {addr:#x} (header layout={:?})",
                hdr.layout
            );
        }
    }

    size
}

#[cfg(feature = "checks")]
unsafe fn format_slot_context(
    slot: *mut Value,
    origin: &'static str,
    parent_obj: Option<usize>,
) -> String {
    if let Some(obj_addr) = parent_obj {
        let obj_ptr =
            unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(obj_addr as *mut ())) };
        let layout = unsafe { obj_ptr.as_ref() }.layout();
        let size = unsafe { obj_ptr.as_ref() }.size_in_bytes();
        let offset = (slot as usize).saturating_sub(obj_addr);
        let word_count = (size / 8).min(6);
        let mut words = [0u64; 6];
        for (i, w) in words.iter_mut().take(word_count).enumerate() {
            *w = unsafe { *((obj_addr as *const u64).add(i)) };
        }
        let extra = if layout == ObjectLayout::Instance {
            let inst_ref = unsafe { obj_ptr.cast::<InstanceObject>().as_ref() };
            let cls = *inst_ref.class();
            let cls_ref = unsafe { cls.as_ref() };
            format!(
                " class={} type_args={} fields={}",
                &**cls_ref.name(),
                *inst_ref.type_args(),
                *inst_ref.fields()
            )
        } else {
            String::new()
        };
        format!(
            "origin={origin} parent=({obj_addr:#x}, {layout:?}{extra}, size={size}, slot_off={offset:#x}) first_words={:#x?}",
            &words[..word_count]
        )
    } else {
        let root_origin = GC_ROOT_ORIGIN.with(std::cell::Cell::get);
        format!("origin={origin} root_origin={root_origin}")
    }
}

#[cfg(feature = "checks")]
unsafe fn validate_value_slot(
    slot: *mut Value,
    val: Value,
    in_frame: bool,
    origin: &'static str,
    parent_obj: Option<usize>,
) {
    assert!(
        !val.header().flags().contains(ValueHeaderFlags::BUSY),
        "GC invariant violation: BUSY flag still set on Value header {:?} during STW GC at {slot:p} ({})",
        val.header(),
        unsafe { format_slot_context(slot, origin, parent_obj) },
    );
    if !val.is_object() && !in_frame {
        let allowed_poisoned = val.is_omitted()
            && parent_obj.is_some_and(|addr| {
                let p = unsafe {
                    ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ()))
                };
                unsafe { p.as_ref() }
                    .flags()
                    .contains(ObjectHeaderFlags::DROPPED)
            });
        assert!(
            !val.is_omitted() || allowed_poisoned,
            "GC invariant violation: OMITTED value outside stack frame at {slot:p} ({})",
            unsafe { format_slot_context(slot, origin, parent_obj) },
        );
    }
    if val.is_object() {
        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;
        assert!(
            addr != 0,
            "GC invariant violation: null payload for object tag {:?} at {slot:p} ({})",
            val.type_tag(),
            unsafe { format_slot_context(slot, origin, parent_obj) },
        );
        assert!(
            addr >= 0x1000 && addr.is_multiple_of(8),
            "GC invariant violation: invalid object pointer {addr:#x} for header {:?} (words=[{hdr_word:#x}, {payload_word:#x}], in_frame={in_frame}) at slot {slot:p} ({})",
            val.header(),
            unsafe { format_slot_context(slot, origin, parent_obj) },
        );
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
            "GC invariant violation: LOCKED flag still set on object header {:?} during Stop-The-World GC at {slot:p} ({})",
            real_hdr.layout,
            unsafe { format_slot_context(slot, origin, parent_obj) },
        );
    }
}

#[inline]
fn deferred_drop_external_backing(deferred: &DeferredDrop) -> Option<usize> {
    match deferred {
        DeferredDrop::String(s) => s.text.as_ref().map(|t| t.as_ptr() as usize),
        DeferredDrop::StringSlice(s) => s.text.as_ref().map(|t| t.as_ptr() as usize),
        DeferredDrop::Bytes(b) => {
            let sl = b.as_atomic_slice();
            (!sl.is_empty()).then_some(sl.as_ptr() as usize)
        }
        DeferredDrop::BytesArc(a) => (!a.is_empty()).then_some(a.as_ptr() as usize),
        DeferredDrop::Type(_)
        | DeferredDrop::RustInstance(_)
        | DeferredDrop::HostClosureHandle(_)
        | DeferredDrop::WatchedFuture(_) => None,
    }
}

#[inline]
fn droppable_external_backing(obj: ThinPtr<Object>) -> Option<(usize, usize)> {
    let layout = unsafe { obj.as_ref() }.layout();
    match layout {
        ObjectLayout::String => unsafe { obj.cast::<StringObject>().as_ref() }
            .text
            .as_ref()
            .map(|text| (text.as_ptr() as usize, text.byte_len())),
        ObjectLayout::StringSlice => unsafe { obj.cast::<StringSliceObject>().as_ref() }
            .text
            .as_ref()
            .map(|text| (text.as_ptr() as usize, text.byte_len())),
        ObjectLayout::Bytes => {
            let bytes = unsafe { obj.cast::<BytesObject>().as_ref() };
            let slice = bytes.as_atomic_slice();
            (!slice.is_empty()).then_some((slice.as_ptr() as usize, slice.len()))
        }
        _ => None,
    }
}

#[inline]
fn account_live_droppable(
    obj: ThinPtr<Object>,
    live_ext_bytes: &mut usize,
    live_owned: &mut usize,
    seen_backings: &mut std::collections::HashSet<usize>,
) {
    if let Some((ptr, byte_len)) = droppable_external_backing(obj) {
        if seen_backings.insert(ptr) {
            *live_ext_bytes = live_ext_bytes.saturating_add(byte_len);
        }
    } else if unsafe { obj.as_ref() }.layout() == ObjectLayout::RustInstance {
        *live_owned += 1;
    }
}

#[inline]
fn account_live_droppable_counted(
    obj: ThinPtr<Object>,
    live_ext_bytes: &mut usize,
    live_owned: &mut usize,
    seen_backings: &mut std::collections::HashMap<usize, usize>,
) {
    if let Some((ptr, byte_len)) = droppable_external_backing(obj) {
        let count = seen_backings.entry(ptr).or_insert(0);
        if *count == 0 {
            *live_ext_bytes = live_ext_bytes.saturating_add(byte_len);
        }
        *count += 1;
    } else if unsafe { obj.as_ref() }.layout() == ObjectLayout::RustInstance {
        *live_owned += 1;
    }
}

// ============================================================================
// Minor GC (Age-Mark Semi-Space Nursery + 512B Dirty-Card Scan + Immix Promote)
// ============================================================================

struct MinorCopier<'a> {
    heap: &'a Heap,
    stw: &'a StwGuard<'a>,
    from_start: usize,
    from_end: usize,
    age_mark: usize,
    to_start: usize,
    to_end: usize,
    to_alloc: usize,
    promoted_bytes: usize,
    deferred_promotion: bool,
    promoted_scan_queue: Vec<usize>,
}

impl MinorCopier<'_> {
    #[inline]
    fn in_from(&self, addr: usize) -> bool {
        addr >= self.from_start && addr < self.from_end
    }

    #[inline]
    fn in_to(&self, addr: usize) -> bool {
        addr >= self.to_start && addr < self.to_end
    }

    /// Copies or promotes one object from `from_space` into `to_space` (if
    /// `old_addr >= age_mark`) or Old-Gen Immix (if `old_addr < age_mark` or
    /// if `to_space` cannot fit it).
    unsafe fn scavenge_object(&mut self, old_addr: usize) -> usize {
        if let Some(fwd) = unsafe { read_forwarded(old_addr) } {
            return fwd.addr().as_ptr() as usize;
        }

        let obj_ptr =
            unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(old_addr as *mut ())) };
        let layout = unsafe { obj_ptr.as_ref() }.layout();
        let size = unsafe { obj_ptr.as_ref() }.size_in_bytes();
        debug_assert!(size >= VALUE_ALIGN && size % VALUE_ALIGN == 0);

        let fits_in_to = self.to_alloc + size <= self.to_end;
        let is_noscan = is_noscan_layout(layout);
        let wants_promote = old_addr < self.age_mark || !fits_in_to;
        let should_promote = if wants_promote && fits_in_to {
            let spaces = unsafe { &*self.heap.spaces.get() };
            if spaces
                .immix
                .has_promotion_headroom(size, is_noscan, &self.heap.va)
            {
                true
            } else {
                // Keep in Nursery `to_space` for this Minor GC and escalate
                // immediately to Major GC so dead LOS/Old-Gen chunks can be
                // swept before promoting.
                self.deferred_promotion = true;
                false
            }
        } else {
            wants_promote
        };

        let new_addr = if should_promote {
            let spaces = unsafe { &mut *self.heap.spaces.get() };
            let dst = spaces.immix.alloc_for_promotion(
                self.stw,
                size,
                is_noscan,
                &self.heap.va,
                &self.heap.cards,
            );
            self.promoted_bytes += size;
            if !is_noscan {
                self.promoted_scan_queue.push(dst);
            }
            dst
        } else {
            let dst = self.to_alloc;
            self.to_alloc += size;
            dst
        };

        unsafe {
            ptr::copy_nonoverlapping(old_addr as *const u8, new_addr as *mut u8, size);
            let new_obj = ThinPtr::<Object>::from_addr(NonNull::new_unchecked(new_addr as *mut ()));
            obj_ptr.as_mut().forward(new_obj);
        }
        new_addr
    }

    #[inline]
    unsafe fn forward_word(&mut self, slot: *mut usize) -> bool {
        let addr = unsafe { *slot };
        if addr == 0 || !self.in_from(addr) {
            return self.in_to(addr);
        }
        let new_addr = unsafe { self.scavenge_object(addr) };
        unsafe { *slot = new_addr };
        self.in_to(new_addr)
    }

    #[inline]
    unsafe fn forward_value(
        &mut self,
        slot: *mut Value,
        in_frame: bool,
        origin: &'static str,
        parent_obj: Option<usize>,
    ) -> bool {
        let val = unsafe { *slot };
        #[cfg(feature = "checks")]
        unsafe {
            validate_value_slot(slot, val, in_frame, origin, parent_obj);
        }
        let _ = (in_frame, origin, parent_obj);

        if !val.is_object() {
            return false;
        }
        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;
        if addr == 0 || !self.in_from(addr) {
            return self.in_to(addr);
        }
        let new_addr = unsafe { self.scavenge_object(addr) };
        unsafe {
            *slot = Value::from_words([hdr_word, new_addr as u64]);
        }
        self.in_to(new_addr)
    }

    /// Drains BOTH `nursery_to` (Cheney BFS) and `promoted_scan_queue` (newly
    /// promoted Old-Gen objects whose child slots may point back into `nursery_to`,
    /// dirtying those cards automatically!).
    unsafe fn drain_queues(&mut self, nursery_scan_ptr: &mut usize) {
        loop {
            let mut did_work = false;
            while *nursery_scan_ptr < self.to_alloc {
                did_work = true;
                let cur = *nursery_scan_ptr;
                let size = unsafe {
                    scan_object_slots(cur, 0, usize::MAX, true, |slot| match slot {
                        SlotRef::Word(w) => {
                            let _ = self.forward_word(w);
                        }
                        SlotRef::Value(v) => {
                            let _ = self.forward_value(v, false, "minor_nursery_scan", Some(cur));
                        }
                    })
                };
                unsafe { visit_rust_instance_payload(cur, self, None) };
                *nursery_scan_ptr += size;
            }
            while let Some(old_obj) = self.promoted_scan_queue.pop() {
                did_work = true;
                let cards = &self.heap.cards;
                let stw = self.stw;
                let heap = self.heap;
                unsafe {
                    scan_object_slots(old_obj, 0, usize::MAX, true, |slot| match slot {
                        SlotRef::Word(w) => {
                            if self.forward_word(w) {
                                cards.mark_card_dirty_stw(stw, w as usize);
                            }
                        }
                        SlotRef::Value(v) => {
                            if self.forward_value(v, false, "minor_promoted_scan", Some(old_obj)) {
                                cards.mark_card_dirty_stw(stw, v as usize);
                            }
                        }
                    });
                    visit_rust_instance_payload(
                        old_obj,
                        self,
                        Some((heap, crate::heap::NURSERY_PROMOTION_MINOR_CYCLES)),
                    );
                }
            }
            if !did_work {
                break;
            }
        }
    }
}

impl RootVisitor for MinorCopier<'_> {
    unsafe fn visit_word(&mut self, slot: *mut usize) {
        let _ = unsafe { self.forward_word(slot) };
    }

    unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool) {
        let _ = unsafe { self.forward_value(slot, in_frame, "minor_root", None) };
    }

    #[inline]
    fn is_minor_gc(&self) -> bool {
        true
    }

    #[inline]
    fn is_nursery_addr(&self, addr: usize) -> bool {
        self.heap.in_nursery(addr)
    }
}

fn collect_minor_stw(
    heap: &Heap,
    stw: &mut StwGuard<'_>,
    roots: &StopTheWorldRoots<'_>,
    needed: usize,
) -> CollectOutcome {
    #[cfg(feature = "gc_verifier")]
    verify_card_table_before_minor(heap, stw);

    let mut outcome = CollectOutcome {
        pending_entombs: Vec::new(),
        revived_drop_hook_count: 0,
        live_bytes: 0,
        is_major: false,
        promoted_bytes: 0,
        old_live_bytes: 0,
        old_committed_bytes: 0,
        large_object_live_bytes: 0,
        dirty_cards_scanned: 0,
        defrag_blocks_evacuated: 0,
        deferred_promotion: false,
        pause_ns: 0,
        stats_line: None,
    };

    let (from_slot, to_slot, from_start, from_end, age_mark, to_start, to_size) = {
        let spaces = heap.spaces_mut(stw);
        let from_slot = spaces.active_slot;
        let to_slot = 1 - from_slot;
        let from_start = spaces.active_nursery_start();
        let from_end = spaces.active_nursery_end();
        let age_mark = spaces.age_mark;
        // Size `to_slot` to at least current `nursery_size` (and large enough for `needed`).
        let to_size = spaces
            .nursery_size
            .max(needed.next_power_of_two())
            .min(spaces.slot_stride);
        spaces.ensure_nursery_slot_committed(to_slot, to_size, &heap.va, &heap.cards);
        let to_start = spaces.nursery_slots[to_slot].base;
        (
            from_slot, to_slot, from_start, from_end, age_mark, to_start, to_size,
        )
    };

    let mut copier = MinorCopier {
        heap,
        stw,
        from_start,
        from_end,
        age_mark,
        to_start,
        to_end: to_start + to_size,
        to_alloc: to_start,
        promoted_bytes: 0,
        deferred_promotion: false,
        promoted_scan_queue: Vec::new(),
    };

    // 1. Scan all GC roots (PackageArena, Mutators, Runtime globals, dirty Scheduler tasks, FinalizerQueue).
    walk_all_roots(heap, roots, &mut copier);

    // 2. Scan dirty 512B cards in Old-Gen `scan_blocks` and non-`noscan` LOS objects!
    let mut dirty_cards_scanned = 0usize;
    {
        // Snapshot the current committed block count (new blocks committed during promotion
        // are scanned via `promoted_scan_queue`, not dirty cards).
        let block_count = unsafe { &*heap.spaces.get() }.immix.blocks.len();
        for blk_idx in 0..block_count {
            let (blk_start, is_noscan, state) = {
                let blk = &unsafe { &*heap.spaces.get() }.immix.blocks[blk_idx];
                (blk.start_addr, blk.is_noscan, blk.state)
            };
            if is_noscan || matches!(state, BlockState::Free | BlockState::Evacuating) {
                continue;
            }
            heap.cards.for_each_dirty_card_in(
                stw,
                blk_start,
                blk_start + IMMIX_BLOCK_SIZE,
                |card_start| {
                    dirty_cards_scanned += 1;
                    let card_end = card_start + CARD_SIZE;
                    heap.cards.clean_card(stw, card_start);
                    let mut still_has_young = false;

                    // Collect live object addresses intersecting `[card_start, card_end)`
                    // using `object_start_bitmap` (0 dead objects touched!).
                    let mut objs_in_card: [usize; 34] = [0; 34];
                    let mut count = 0usize;
                    {
                        let blk = &unsafe { &*heap.spaces.get() }.immix.blocks[blk_idx];
                        let start_g = (card_start - blk_start) >> 4;
                        let end_g = (card_end - blk_start) >> 4;
                        if let Some(prev_g) = blk.find_object_start_le(start_g) {
                            let prev_addr = blk_start + (prev_g << 4);
                            let prev_size = unsafe { object_byte_size(prev_addr) };
                            if prev_addr + prev_size > card_start {
                                objs_in_card[count] = prev_addr;
                                count += 1;
                            }
                        }
                        let scan_from = if count > 0 && objs_in_card[0] == card_start {
                            start_g + 1
                        } else {
                            start_g
                        };
                        blk.for_each_object_start_in_granules(scan_from, end_g, |addr| {
                            if count < objs_in_card.len() {
                                objs_in_card[count] = addr;
                                count += 1;
                            }
                        });
                    }

                    for &obj_addr in &objs_in_card[..count] {
                        unsafe {
                            scan_object_slots(obj_addr, card_start, card_end, true, |slot| {
                                match slot {
                                    SlotRef::Word(w) => {
                                        if copier.forward_word(w) {
                                            still_has_young = true;
                                        }
                                    }
                                    SlotRef::Value(v) => {
                                        if copier.forward_value(
                                            v,
                                            false,
                                            "minor_dirty_card_old",
                                            Some(obj_addr),
                                        ) {
                                            still_has_young = true;
                                        }
                                    }
                                }
                            });
                        }
                    }

                    if still_has_young {
                        heap.cards.mark_card_dirty_stw(stw, card_start);
                    }
                },
            );
        }

        // Scan dirty cards in live non-`noscan` LOS objects!
        let large_object_ranges: Vec<(usize, usize)> = {
            let los = heap.large_object_space.lock().unwrap();
            los.objects
                .values()
                .filter(|e| !e.is_noscan)
                .map(|e| (e.start, e.obj_size))
                .collect()
        };
        for (large_object_start, large_object_size) in large_object_ranges {
            heap.cards.for_each_dirty_card_in(
                stw,
                large_object_start,
                large_object_start + large_object_size,
                |card_start| {
                    dirty_cards_scanned += 1;
                    let card_end = card_start + CARD_SIZE;
                    heap.cards.clean_card(stw, card_start);
                    let mut still_has_young = false;
                    unsafe {
                        scan_object_slots(large_object_start, card_start, card_end, true, |slot| {
                            match slot {
                                SlotRef::Word(w) => {
                                    if copier.forward_word(w) {
                                        still_has_young = true;
                                    }
                                }
                                SlotRef::Value(v) => {
                                    if copier.forward_value(
                                        v,
                                        false,
                                        "minor_dirty_card_los",
                                        Some(large_object_start),
                                    ) {
                                        still_has_young = true;
                                    }
                                }
                            }
                        });
                    }
                    if still_has_young {
                        heap.cards.mark_card_dirty_stw(stw, card_start);
                    }
                },
            );
        }
    }

    // 2b. Scan remembered `TraceRustPayload` instances that may hold Nursery `Value`s
    //     (works on both scheduled and standalone workers without a scheduler).
    {
        let mut dirty = heap
            .dirty_traced_payloads
            .try_lock()
            .expect("STW GC: dirty_traced_payloads held across safepoint");
        dirty.retain(|weak| {
            let Some(payload) = weak.upgrade() else {
                return false;
            };
            // SAFETY: STW GC holds exclusive world ownership.
            unsafe { payload.visit_roots(&mut copier) };
            let prev = payload.gc_nursery_dirty().load(Ordering::Relaxed);
            let next_count = (prev & bex2_heap_types::TRACE_PAYLOAD_DIRTY_MASK).saturating_sub(1);
            payload.gc_nursery_dirty().store(
                (prev & bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT) | next_count,
                Ordering::Relaxed,
            );
            next_count > 0
        });
    }

    // 3. Drain Cheney BFS & newly promoted Old-Gen objects.
    let mut nursery_scan_ptr = to_start;
    unsafe { copier.drain_queues(&mut nursery_scan_ptr) };

    // 4. Revive unreachable `young_cleanup_instances` (`old_cleanup_instances` untouched!).
    {
        let mut young_cu = heap.young_drop_hook_instances.lock().unwrap();
        let mut old_cu = heap.old_drop_hook_instances.lock().unwrap();
        let mut surviving_young = Vec::new();
        let mut dead_drop_hooks: Vec<(u32, usize)> = Vec::new();
        for old_ptr in young_cu.drain(..) {
            let addr = old_ptr.addr().as_ptr() as usize;
            let drop_done = ObjectHeaderFlags::DROPPED;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    if !unsafe { fwd.as_ref() }.flags().intersects(drop_done) {
                        let inst = unsafe { fwd.cast::<InstanceObject>() };
                        if copier.in_to(fwd.addr().as_ptr() as usize) {
                            surviving_young.push(inst);
                        } else {
                            old_cu.push(inst);
                        }
                    }
                } else if !unsafe { old_ptr.cast::<Object>().as_ref() }
                    .flags()
                    .intersects(drop_done)
                {
                    let class = unsafe { *old_ptr.as_ref().class() };
                    let real_class = unsafe { resolve_class_ptr(class, from_start, from_end) };
                    let real_class_ref = unsafe { real_class.as_ref() };
                    if let Some(idx) = real_class_ref.drop_hook().get() {
                        if verify_drops_enabled() {
                            let cls_name = &**real_class_ref.name();
                            #[allow(clippy::print_stderr)]
                            {
                                eprintln!("MISSED DROP on {cls_name}");
                            }
                            std::process::abort();
                        }
                        dead_drop_hooks.push((idx, addr));
                    }
                }
            } else if !unsafe { old_ptr.cast::<Object>().as_ref() }
                .flags()
                .intersects(drop_done)
            {
                old_cu.push(old_ptr);
            }
        }
        *young_cu = surviving_young;
        drop(old_cu);
        drop(young_cu);

        for (drop_method_index, addr) in dead_drop_hooks {
            let new_addr = unsafe { copier.scavenge_object(addr) };
            let inst_ptr = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(new_addr as *mut ()))
            };
            heap.finalizer_queue
                .push_stw(copier.stw, inst_ptr, drop_method_index);
            outcome.revived_drop_hook_count += 1;
        }
        unsafe { copier.drain_queues(&mut nursery_scan_ptr) };
    }

    // 5. Sweep ONLY `young_droppables` + `mutator.local_droppables` (`old_droppables` untouched!).
    // Extract dead Rust ownership directly into `DeferredDrop` during STW (zero `Drop` runs here!)
    // so `from_slot` can be recycled and poisoned immediately with zero STW blocking.
    let mut deferred_drops = Vec::new();
    let mut surviving_young_ext_bytes = 0usize;
    let mut surviving_young_owned = 0usize;
    let mut seen_young_backings = std::collections::HashSet::new();
    let mut promoted_ext_bytes = 0usize;
    let mut promoted_owned = 0usize;
    let mut seen_promoted_backings = std::collections::HashSet::new();
    {
        let mut young_drops = heap.young_droppables.lock().unwrap();
        let mut old_drops = heap.old_droppables.lock().unwrap();
        let mut large_object_drops = heap.large_object_droppables.lock().unwrap();
        let mut surviving_young = Vec::new();

        let mut sweep_one = |old_ptr: ThinPtr<Object>| {
            let addr = old_ptr.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    let fwd_addr = fwd.addr().as_ptr() as usize;
                    if copier.in_to(fwd_addr) {
                        account_live_droppable(
                            fwd,
                            &mut surviving_young_ext_bytes,
                            &mut surviving_young_owned,
                            &mut seen_young_backings,
                        );
                        surviving_young.push(fwd);
                    } else {
                        account_live_droppable(
                            fwd,
                            &mut promoted_ext_bytes,
                            &mut promoted_owned,
                            &mut seen_promoted_backings,
                        );
                        old_drops.push(fwd);
                    }
                } else if let Some(deferred) = unsafe { extract_deferred_drop(old_ptr) } {
                    if let Some(ptr) = deferred_drop_external_backing(&deferred) {
                        heap.untrack_external_backing(ptr);
                    }
                    deferred_drops.push(deferred);
                }
            } else if heap.in_large_object_space(addr) {
                account_live_droppable(
                    old_ptr,
                    &mut promoted_ext_bytes,
                    &mut promoted_owned,
                    &mut seen_promoted_backings,
                );
                large_object_drops.push(old_ptr);
            } else if heap.in_old(addr) {
                account_live_droppable(
                    old_ptr,
                    &mut promoted_ext_bytes,
                    &mut promoted_owned,
                    &mut seen_promoted_backings,
                );
                old_drops.push(old_ptr);
            } else {
                account_live_droppable(
                    old_ptr,
                    &mut surviving_young_ext_bytes,
                    &mut surviving_young_owned,
                    &mut seen_young_backings,
                );
                surviving_young.push(old_ptr);
            }
        };

        for old_ptr in young_drops.drain(..) {
            sweep_one(old_ptr);
        }
        for mutator in roots.mutators {
            if !mutator.local_droppables.is_null() {
                for old_ptr in unsafe { (*mutator.local_droppables).drain(..) } {
                    sweep_one(old_ptr);
                }
            }
        }
        *young_drops = surviving_young;
    }

    // 5b. Sweep watched futures residing in Nursery (`from_start..from_end`).
    {
        let mut guard = heap.watched_futures.lock().unwrap();
        let mut surviving = Vec::with_capacity(guard.len());
        for mut w in guard.drain(..) {
            let addr = w.future.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    w.future = unsafe { fwd.cast::<FutureObject>() };
                    surviving.push(w);
                } else {
                    let flags = unsafe { w.future.as_ref().flags.load(Ordering::Acquire) };
                    let func = if flags & FutureFlags::OBSERVED.bits() == 0 {
                        w.on_unobserved
                    } else {
                        w.on_observed
                    };
                    deferred_drops.push(DeferredDrop::WatchedFuture(WatchedCallback {
                        func,
                        data: w.data,
                    }));
                }
            } else {
                surviving.push(w);
            }
        }
        *guard = surviving;
    }

    // 5c. Sweep weak roots (`Heap::roots` and extra weak root visitors) residing in Nursery.
    let mut sweep_nursery_weak = |slot: *mut Value| {
        let val = unsafe { *slot };
        if !val.is_object() {
            return;
        }
        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;
        if addr >= from_start && addr < from_end {
            if let Some(fwd) = unsafe { read_forwarded(addr) } {
                unsafe {
                    *slot = Value::from_words([hdr_word, fwd.addr().as_ptr() as u64]);
                }
            } else {
                unsafe {
                    *slot = Value::NULL;
                }
            }
        }
    };
    heap.roots.visit_weak_roots(&mut sweep_nursery_weak);
    for &(weak_fn, ctx) in roots.extra_weak_visitors {
        unsafe {
            weak_fn(ctx, &mut sweep_nursery_weak);
        }
    }

    // All young droppables were just swept: clear young pressure counters,
    // record surviving young external bytes for external-byte cap enforcement,
    // and charge droppables promoted into Old-Gen/LOS toward Major escalation.
    let _ = surviving_young_owned;
    heap.owned_since_gc.store(0, Ordering::Relaxed);
    heap.external_bytes_since_gc.store(0, Ordering::Relaxed);
    heap.young_external_bytes_live
        .store(surviving_young_ext_bytes, Ordering::Relaxed);
    if promoted_owned > 0 {
        heap.old_owned_since_major
            .fetch_add(promoted_owned, Ordering::Relaxed);
    }
    if promoted_ext_bytes > 0 {
        heap.old_external_bytes_since_major
            .fetch_add(promoted_ext_bytes, Ordering::Relaxed);
    }

    let young_live = copier.to_alloc.saturating_sub(to_start);
    let promoted_bytes = copier.promoted_bytes;
    let deferred_promotion = copier.deferred_promotion;
    let new_age_mark = copier.to_alloc;
    drop(copier);

    // 6. Immediately retire & poison `from_slot` and queue extracted drops + STW-deferred
    // CoW `BytesObject` backing arcs for post-STW `in_native`.
    let _ = from_slot;
    #[cfg(feature = "gc_verifier")]
    heap.poison_nursery_slot(stw, from_slot);
    for arc in std::mem::take(&mut *heap.retired_cow_bytes.lock().unwrap()) {
        if !arc.is_empty() {
            heap.untrack_external_backing(arc.as_ptr() as usize);
        }
        deferred_drops.push(DeferredDrop::BytesArc(arc));
    }
    if !deferred_drops.is_empty() {
        outcome.pending_entombs.push(PendingEntombs {
            drops: deferred_drops,
        });
    }

    // 7. Publish flipped Nursery (`to_slot`) & telemetry.
    let (old_live, old_committed, large_object_live) = {
        let spaces = heap.spaces_mut(stw);
        spaces.active_slot = to_slot;
        spaces.nursery_size = to_size;
        spaces.age_mark = new_age_mark;
        let old_live =
            spaces.immix.live_bytes_after_major + spaces.immix.bytes_promoted_since_major;
        let old_committed = spaces.immix.committed_bytes();
        let large_object_live = heap.large_object_space.lock().unwrap().total_live_bytes();
        (old_live, old_committed, large_object_live)
    };

    heap.publish_space_after_gc(stw, to_start, to_size, to_start + young_live, false);

    outcome.live_bytes = young_live + old_live + large_object_live;
    outcome.promoted_bytes = promoted_bytes;
    outcome.old_live_bytes = old_live;
    outcome.old_committed_bytes = old_committed;
    outcome.large_object_live_bytes = large_object_live;
    outcome.dirty_cards_scanned = dirty_cards_scanned;
    outcome.deferred_promotion = deferred_promotion;
    outcome
}

// ============================================================================
// Major GC (Full Mark + Sweep + Bounded Immix Defrag + OS Page Reclaim)
// ============================================================================

struct MajorMarker<'a> {
    heap: &'a Heap,
    stw: &'a StwGuard<'a>,
    from_start: usize,
    from_end: usize,
    promoted_bytes: usize,
    mark_stack: Vec<usize>,
}

impl MajorMarker<'_> {
    #[inline]
    fn in_from(&self, addr: usize) -> bool {
        addr >= self.from_start && addr < self.from_end
    }

    /// Promotes a Nursery object directly into Old-Gen Immix and marks it, OR
    /// marks an existing Old-Gen Immix / LOS object in its side bitmap.
    unsafe fn mark_or_promote(&mut self, addr: usize) -> usize {
        if self.in_from(addr) {
            if let Some(fwd) = unsafe { read_forwarded(addr) } {
                return fwd.addr().as_ptr() as usize;
            }
            let obj_ptr =
                unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
            let layout = unsafe { obj_ptr.as_ref() }.layout();
            let size = unsafe { obj_ptr.as_ref() }.size_in_bytes();
            let is_noscan = is_noscan_layout(layout);

            let spaces = unsafe { &mut *self.heap.spaces.get() };
            let dst = spaces.immix.alloc_for_promotion(
                self.stw,
                size,
                is_noscan,
                &self.heap.va,
                &self.heap.cards,
            );
            unsafe {
                ptr::copy_nonoverlapping(addr as *const u8, dst as *mut u8, size);
                let new_obj = ThinPtr::<Object>::from_addr(NonNull::new_unchecked(dst as *mut ()));
                obj_ptr.as_mut().forward(new_obj);
            }
            // Also record in `mark_bitmap` (avoiding double-counting `live_bytes`).
            let blk_idx = spaces.immix.block_index(dst);
            let blk = spaces.immix.block_mut(blk_idx);
            let newly_marked = blk.mark_object(dst, size);
            debug_assert!(newly_marked);
            #[allow(clippy::cast_possible_truncation)]
            {
                blk.live_bytes = blk.live_bytes.saturating_sub(size as u32);
            }

            self.promoted_bytes += size;
            if !is_noscan {
                self.mark_stack.push(dst);
            }
            return dst;
        }

        if self.heap.in_old(addr) {
            let spaces = unsafe { &mut *self.heap.spaces.get() };
            let blk_idx = spaces.immix.block_index(addr);
            let is_noscan = spaces.immix.block(blk_idx).is_noscan;
            let size = unsafe { object_byte_size(addr) };
            if spaces.immix.block_mut(blk_idx).mark_object(addr, size) && !is_noscan {
                self.mark_stack.push(addr);
            }
            return addr;
        }

        if self.heap.in_large_object_space(addr) {
            let mut los = self.heap.large_object_space.lock().unwrap();
            if let Some(is_noscan) = los.mark_object(self.stw, addr)
                && !is_noscan
            {
                self.mark_stack.push(addr);
            }
            return addr;
        }

        // Permanent sentinel or PackageArena object (not collected).
        addr
    }

    #[inline]
    unsafe fn visit_word_slot(&mut self, slot: *mut usize) {
        let addr = unsafe { *slot };
        if addr == 0 {
            return;
        }
        let new_addr = unsafe { self.mark_or_promote(addr) };
        if new_addr != addr {
            unsafe { *slot = new_addr };
        }
    }

    #[inline]
    unsafe fn visit_value_slot(
        &mut self,
        slot: *mut Value,
        in_frame: bool,
        origin: &'static str,
        parent_obj: Option<usize>,
    ) {
        let val = unsafe { *slot };
        #[cfg(feature = "checks")]
        unsafe {
            validate_value_slot(slot, val, in_frame, origin, parent_obj);
        }
        let _ = (in_frame, origin, parent_obj);
        if !val.is_object() {
            return;
        }
        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;
        if addr == 0 {
            return;
        }
        let new_addr = unsafe { self.mark_or_promote(addr) };
        if new_addr != addr {
            unsafe {
                *slot = Value::from_words([hdr_word, new_addr as u64]);
            }
        }
    }

    unsafe fn drain_mark_stack(&mut self) {
        while let Some(obj_addr) = self.mark_stack.pop() {
            unsafe {
                scan_object_slots(obj_addr, 0, usize::MAX, true, |slot| match slot {
                    SlotRef::Word(w) => self.visit_word_slot(w),
                    SlotRef::Value(v) => {
                        self.visit_value_slot(v, false, "major_mark_scan", Some(obj_addr));
                    }
                });
                let heap = self.heap;
                visit_rust_instance_payload(obj_addr, self, Some((heap, 0)));
            }
        }
    }
}

impl RootVisitor for MajorMarker<'_> {
    unsafe fn visit_word(&mut self, slot: *mut usize) {
        unsafe { self.visit_word_slot(slot) };
    }

    unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool) {
        unsafe { self.visit_value_slot(slot, in_frame, "major_root", None) };
    }
}

/// Pointer-rewriting visitor used after bounded Immix defragmentation to
/// update all references pointing into `Evacuating` blocks.
struct DefragFixup<'a> {
    heap: &'a Heap,
}

impl DefragFixup<'_> {
    #[inline]
    unsafe fn fixup_addr(&self, addr: usize) -> usize {
        if !self.heap.in_old(addr) {
            return addr;
        }
        let spaces = unsafe { &*self.heap.spaces.get() };
        let blk_idx = spaces.immix.block_index(addr);
        if spaces.immix.block(blk_idx).state == BlockState::Evacuating {
            let fwd = unsafe { read_forwarded(addr) }
                .expect("defrag fixup encountered unforwarded object in Evacuating block");
            fwd.addr().as_ptr() as usize
        } else {
            addr
        }
    }

    #[inline]
    unsafe fn fixup_word(&self, slot: *mut usize) {
        let addr = unsafe { *slot };
        if addr == 0 {
            return;
        }
        let new_addr = unsafe { self.fixup_addr(addr) };
        if new_addr != addr {
            unsafe { *slot = new_addr };
        }
    }

    #[inline]
    unsafe fn fixup_value(&self, slot: *mut Value) {
        let val = unsafe { *slot };
        if !val.is_object() {
            return;
        }
        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;
        if addr == 0 {
            return;
        }
        let new_addr = unsafe { self.fixup_addr(addr) };
        if new_addr != addr {
            unsafe {
                *slot = Value::from_words([hdr_word, new_addr as u64]);
            }
        }
    }
}

impl RootVisitor for DefragFixup<'_> {
    unsafe fn visit_word(&mut self, slot: *mut usize) {
        unsafe { self.fixup_word(slot) };
    }

    unsafe fn visit_value(&mut self, slot: *mut Value, _in_frame: bool) {
        unsafe { self.fixup_value(slot) };
    }
}

fn collect_major_stw(
    heap: &Heap,
    stw: &mut StwGuard<'_>,
    roots: &StopTheWorldRoots<'_>,
    needed: usize,
    mut outcome: CollectOutcome,
) -> CollectOutcome {
    let major_budget_guard = heap.va.begin_major_gc_budget();

    let (from_slot, to_slot, from_start, from_end, to_start, to_size) = {
        let spaces = heap.spaces_mut(stw);
        let from_slot = spaces.active_slot;
        let to_slot = 1 - from_slot;
        let from_start = spaces.active_nursery_start();
        let from_end = spaces.active_nursery_end();
        let to_size = spaces
            .initial_nursery_size
            .max(needed.next_power_of_two())
            .min(spaces.slot_stride);
        spaces.ensure_nursery_slot_committed(to_slot, to_size, &heap.va, &heap.cards);
        let to_start = spaces.nursery_slots[to_slot].base;

        // 1. Reset Immix marks on ALL non-Free blocks (zero `PendingEntomb` blocks exist!).
        spaces.immix.scan_pool.reset_active();
        spaces.immix.scan_pool.recyclable.clear();
        spaces.immix.noscan_pool.reset_active();
        spaces.immix.noscan_pool.recyclable.clear();
        for blk in &mut spaces.immix.blocks {
            if blk.state != BlockState::Free {
                blk.clear_marks();
            }
        }
        (from_slot, to_slot, from_start, from_end, to_start, to_size)
    };
    heap.large_object_space.lock().unwrap().clear_marks(stw);

    // 2. Mark all reachable objects (promoting any Nursery survivors straight to Old-Gen Immix!).
    //    Clear Minor-GC remembered `TraceRustPayload` entries without tracing them directly:
    //    live payloads are traced via `RustPayloadVTable::traced`, and all surviving Nursery
    //    objects are promoted to Old-Gen, so unreachable payloads collect cleanly.
    {
        let mut dirty = heap
            .dirty_traced_payloads
            .try_lock()
            .expect("STW GC: dirty_traced_payloads held across safepoint");
        for weak in dirty.drain(..) {
            if let Some(payload) = weak.upgrade() {
                payload.gc_nursery_dirty().fetch_and(
                    bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT,
                    Ordering::Relaxed,
                );
            }
        }
    }
    let mut marker = MajorMarker {
        heap,
        stw,
        from_start,
        from_end,
        promoted_bytes: 0,
        mark_stack: Vec::new(),
    };
    walk_all_roots(heap, roots, &mut marker);
    unsafe { marker.drain_mark_stack() };

    // 3. Revive unreachable `young_cleanup_instances` + `old_cleanup_instances`.
    {
        let mut young_cu = heap.young_drop_hook_instances.lock().unwrap();
        let mut old_cu = heap.old_drop_hook_instances.lock().unwrap();
        let mut surviving_old = Vec::new();
        let mut dead_drop_hooks: Vec<(u32, usize)> = Vec::new();

        let is_live_or_fwd = |addr: usize| -> Option<usize> {
            if addr >= from_start && addr < from_end {
                unsafe { read_forwarded(addr) }.map(|p| p.addr().as_ptr() as usize)
            } else if heap.in_old(addr) {
                let spaces = unsafe { &*heap.spaces.get() };
                let idx = spaces.immix.block_index(addr);
                spaces.immix.block(idx).is_marked(addr).then_some(addr)
            } else if heap.in_large_object_space(addr) {
                let los = heap.large_object_space.lock().unwrap();
                los.objects.get(&addr).filter(|e| e.marked).map(|_| addr)
            } else {
                Some(addr)
            }
        };

        for old_ptr in young_cu.drain(..).chain(old_cu.drain(..)) {
            let addr = old_ptr.addr().as_ptr() as usize;
            let drop_done = ObjectHeaderFlags::DROPPED;
            if let Some(live_addr) = is_live_or_fwd(addr) {
                let live_obj = unsafe {
                    ThinPtr::<Object>::from_addr(NonNull::new_unchecked(live_addr as *mut ()))
                };
                if !unsafe { live_obj.as_ref() }.flags().intersects(drop_done) {
                    surviving_old.push(unsafe { live_obj.cast::<InstanceObject>() });
                }
            } else if !unsafe { old_ptr.cast::<Object>().as_ref() }
                .flags()
                .intersects(drop_done)
            {
                let class = unsafe { *old_ptr.as_ref().class() };
                let real_class = unsafe { resolve_class_ptr(class, from_start, from_end) };
                let real_class_ref = unsafe { real_class.as_ref() };
                if let Some(idx) = real_class_ref.drop_hook().get() {
                    if verify_drops_enabled() {
                        let cls_name = &**real_class_ref.name();
                        #[allow(clippy::print_stderr)]
                        {
                            eprintln!("MISSED DROP on {cls_name}");
                        }
                        std::process::abort();
                    }
                    dead_drop_hooks.push((idx, addr));
                }
            }
        }
        *old_cu = surviving_old;
        drop(old_cu);
        drop(young_cu);

        for (drop_method_index, addr) in dead_drop_hooks {
            let live_addr = unsafe { marker.mark_or_promote(addr) };
            let inst_ptr = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(live_addr as *mut ()))
            };
            heap.finalizer_queue
                .push_stw(marker.stw, inst_ptr, drop_method_index);
            outcome.revived_drop_hook_count += 1;
        }
        unsafe { marker.drain_mark_stack() };
    }

    let promoted_bytes = marker.promoted_bytes;
    drop(marker);

    // 4. Sweep ALL three droppable lists (`young`, `old`, `los`) + `local_droppables`.
    // Extract dead Rust ownership directly into `DeferredDrop` during STW (zero `Drop` runs here!)
    // so every Nursery slot, Immix block, and LOS extent can be classified and reclaimed immediately.
    let mut live_ext_bytes = 0usize;
    let mut live_owned = 0usize;
    let mut seen_live_backings = std::collections::HashMap::new();
    let mut deferred_drops = Vec::new();
    // 4a. Sweep watched futures across Nursery, Old-Gen, and LOS before defrag.
    {
        let mut guard = heap.watched_futures.lock().unwrap();
        let mut surviving = Vec::with_capacity(guard.len());
        for mut w in guard.drain(..) {
            let addr = w.future.addr().as_ptr() as usize;
            let live_ptr = if addr >= from_start && addr < from_end {
                unsafe { read_forwarded(addr) }.map(|fwd| unsafe { fwd.cast::<FutureObject>() })
            } else if heap.in_old(addr) {
                let spaces = unsafe { &*heap.spaces.get() };
                let blk_idx = spaces.immix.block_index(addr);
                spaces
                    .immix
                    .block(blk_idx)
                    .is_marked(addr)
                    .then_some(w.future)
            } else if heap.in_large_object_space(addr) {
                let los = heap.large_object_space.lock().unwrap();
                los.objects
                    .get(&addr)
                    .is_some_and(|entry| entry.marked)
                    .then_some(w.future)
            } else {
                Some(w.future)
            };
            if let Some(new_ptr) = live_ptr {
                w.future = new_ptr;
                surviving.push(w);
            } else {
                let flags = unsafe { w.future.as_ref().flags.load(Ordering::Acquire) };
                let func = if flags & FutureFlags::OBSERVED.bits() == 0 {
                    w.on_unobserved
                } else {
                    w.on_observed
                };
                deferred_drops.push(DeferredDrop::WatchedFuture(WatchedCallback {
                    func,
                    data: w.data,
                }));
            }
        }
        *guard = surviving;
    }
    // 4a'. Sweep weak roots (`Heap::roots` and extra weak root visitors) across Nursery, Old-Gen, and LOS before defrag.
    let mut sweep_major_weak = |slot: *mut Value| {
        let val = unsafe { *slot };
        if !val.is_object() {
            return;
        }
        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;
        if addr >= from_start && addr < from_end {
            if let Some(fwd) = unsafe { read_forwarded(addr) } {
                unsafe {
                    *slot = Value::from_words([hdr_word, fwd.addr().as_ptr() as u64]);
                }
            } else {
                unsafe {
                    *slot = Value::NULL;
                }
            }
        } else if heap.in_old(addr) {
            let spaces = unsafe { &*heap.spaces.get() };
            let blk_idx = spaces.immix.block_index(addr);
            if !spaces.immix.block(blk_idx).is_marked(addr) {
                unsafe {
                    *slot = Value::NULL;
                }
            }
        } else if heap.in_large_object_space(addr) {
            let los = heap.large_object_space.lock().unwrap();
            if !los.objects.get(&addr).is_some_and(|entry| entry.marked) {
                unsafe {
                    *slot = Value::NULL;
                }
            }
        }
    };
    heap.roots.visit_weak_roots(&mut sweep_major_weak);
    for &(weak_fn, ctx) in roots.extra_weak_visitors {
        unsafe {
            weak_fn(ctx, &mut sweep_major_weak);
        }
    }
    {
        let mut young_drops = heap.young_droppables.lock().unwrap();
        let mut old_drops = heap.old_droppables.lock().unwrap();
        let mut large_object_drops = heap.large_object_droppables.lock().unwrap();
        let mut surviving_old = Vec::new();
        let mut surviving_large_objects = Vec::new();

        let mut process = |ptr: ThinPtr<Object>| {
            let addr = ptr.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    account_live_droppable_counted(
                        fwd,
                        &mut live_ext_bytes,
                        &mut live_owned,
                        &mut seen_live_backings,
                    );
                    surviving_old.push(fwd);
                } else if let Some(deferred) = unsafe { extract_deferred_drop(ptr) } {
                    deferred_drops.push(deferred);
                }
            } else if heap.in_old(addr) {
                let spaces = unsafe { &*heap.spaces.get() };
                let blk_idx = spaces.immix.block_index(addr);
                if spaces.immix.block(blk_idx).is_marked(addr) {
                    account_live_droppable_counted(
                        ptr,
                        &mut live_ext_bytes,
                        &mut live_owned,
                        &mut seen_live_backings,
                    );
                    surviving_old.push(ptr);
                } else if let Some(deferred) = unsafe { extract_deferred_drop(ptr) } {
                    deferred_drops.push(deferred);
                }
            } else if heap.in_large_object_space(addr) {
                let is_marked = {
                    let los = heap.large_object_space.lock().unwrap();
                    los.objects.get(&addr).map(|entry| entry.marked)
                };
                match is_marked {
                    Some(true) => {
                        account_live_droppable_counted(
                            ptr,
                            &mut live_ext_bytes,
                            &mut live_owned,
                            &mut seen_live_backings,
                        );
                        surviving_large_objects.push(ptr);
                    }
                    Some(false) => {
                        if let Some(deferred) = unsafe { extract_deferred_drop(ptr) } {
                            deferred_drops.push(deferred);
                        }
                    }
                    None => {}
                }
            } else {
                account_live_droppable_counted(
                    ptr,
                    &mut live_ext_bytes,
                    &mut live_owned,
                    &mut seen_live_backings,
                );
                surviving_old.push(ptr);
            }
        };

        for p in young_drops.drain(..) {
            process(p);
        }
        for mutator in roots.mutators {
            if !mutator.local_droppables.is_null() {
                for p in unsafe { (*mutator.local_droppables).drain(..) } {
                    process(p);
                }
            }
        }
        for p in old_drops.drain(..) {
            process(p);
        }
        for p in large_object_drops.drain(..) {
            process(p);
        }

        *old_drops = surviving_old;
        *large_object_drops = surviving_large_objects;
    }

    heap.owned_live_after_gc
        .store(live_owned, Ordering::Relaxed);
    heap.owned_since_gc.store(0, Ordering::Relaxed);
    heap.old_owned_since_major.store(0, Ordering::Relaxed);
    heap.external_bytes_live
        .store(live_ext_bytes, Ordering::Relaxed);
    heap.young_external_bytes_live.store(0, Ordering::Relaxed);
    heap.external_bytes_since_gc.store(0, Ordering::Relaxed);
    heap.old_external_bytes_since_major
        .store(0, Ordering::Relaxed);
    heap.replace_tracked_external_backings(seen_live_backings);

    // 5. Sync `object_start_bitmap = mark_bitmap` on every live Immix block
    //    (erases ALL dead objects, even those sharing a 128B line with a live neighbor!).
    let mut evac_candidates: Vec<usize> = Vec::new();
    {
        let spaces = heap.spaces_mut(stw);
        let mut evac_budget_used = 0usize;
        for (idx, blk) in spaces.immix.blocks.iter_mut().enumerate() {
            if blk.state == BlockState::Free {
                continue;
            }
            blk.object_start_bitmap = blk.mark_bitmap;
            if blk.live_bytes > 0
                && (blk.live_bytes as usize) < DEFRAG_LIVE_THRESHOLD
                && evac_budget_used + (blk.live_bytes as usize) <= DEFRAG_BUDGET_BYTES
            {
                evac_candidates.push(idx);
                evac_budget_used += blk.live_bytes as usize;
            }
        }
    }

    // 6. Optional Bounded Opportunistic Defragmentation (only when >= 4 sparse blocks exist).
    let mut defrag_blocks_evacuated = 0usize;
    if evac_candidates.len() >= 4 {
        defrag_blocks_evacuated = evac_candidates.len();
        {
            let spaces = heap.spaces_mut(stw);
            // Reset active pools so defrag allocates strictly into fresh/free blocks.
            spaces.immix.scan_pool.reset_active();
            spaces.immix.noscan_pool.reset_active();
            for &idx in &evac_candidates {
                spaces.immix.block_mut(idx).state = BlockState::Evacuating;
            }
        }

        // Evacuate live objects from each `Evacuating` block into fresh Immix blocks.
        for &src_idx in &evac_candidates {
            let (is_noscan, live_addrs): (bool, Vec<usize>) = {
                let spaces = unsafe { &*heap.spaces.get() };
                let blk = spaces.immix.block(src_idx);
                let mut addrs = Vec::new();
                blk.for_each_marked_object(|a| addrs.push(a));
                (blk.is_noscan, addrs)
            };

            for old_addr in live_addrs {
                let size = unsafe { object_byte_size(old_addr) };
                let new_addr = {
                    let spaces = unsafe { &mut *heap.spaces.get() };
                    spaces
                        .immix
                        .alloc_for_defrag(stw, size, is_noscan, &heap.va, &heap.cards)
                };
                unsafe {
                    ptr::copy_nonoverlapping(old_addr as *const u8, new_addr as *mut u8, size);
                    let old_obj =
                        ThinPtr::<Object>::from_addr(NonNull::new_unchecked(old_addr as *mut ()));
                    let new_obj =
                        ThinPtr::<Object>::from_addr(NonNull::new_unchecked(new_addr as *mut ()));
                    old_obj.as_mut().forward(new_obj);
                }
            }
        }

        // Fixup pass: rewrite every pointer referencing an `Evacuating` block!
        let mut fixup = DefragFixup { heap };
        walk_all_roots(heap, roots, &mut fixup);

        // Fixup `old_droppables` and `old_cleanup_instances`.
        for p in heap.old_droppables.lock().unwrap().iter_mut() {
            unsafe { fixup.fixup_word((&raw mut *p).cast::<usize>()) };
        }
        for p in heap.old_drop_hook_instances.lock().unwrap().iter_mut() {
            unsafe { fixup.fixup_word((&raw mut *p).cast::<usize>()) };
        }
        for w in heap.watched_futures.lock().unwrap().iter_mut() {
            unsafe { fixup.fixup_word((&raw mut w.future).cast::<usize>()) };
        }
        heap.roots.visit_weak_roots(&mut |slot: *mut Value| {
            unsafe { fixup.fixup_value(slot) };
        });
        for &(weak_fn, ctx) in roots.extra_weak_visitors {
            unsafe {
                weak_fn(ctx, &mut |slot: *mut Value| {
                    fixup.fixup_value(slot);
                });
            }
        }

        // Fixup all marked objects in non-evacuating `scan_blocks` & live non-`noscan` LOS.
        let block_count = unsafe { &*heap.spaces.get() }.immix.blocks.len();
        for blk_idx in 0..block_count {
            let live_addrs: Vec<usize> = {
                let spaces = unsafe { &*heap.spaces.get() };
                let blk = spaces.immix.block(blk_idx);
                if blk.is_noscan || matches!(blk.state, BlockState::Free | BlockState::Evacuating) {
                    continue;
                }
                let mut addrs = Vec::new();
                blk.for_each_marked_object(|a| addrs.push(a));
                addrs
            };
            for obj_addr in live_addrs {
                unsafe {
                    scan_object_slots(obj_addr, 0, usize::MAX, false, |slot| match slot {
                        SlotRef::Word(w) => fixup.fixup_word(w),
                        SlotRef::Value(v) => fixup.fixup_value(v),
                    });
                    visit_rust_instance_payload(obj_addr, &mut fixup, None);
                }
            }
        }
        let live_large_objects: Vec<usize> = {
            let los = heap.large_object_space.lock().unwrap();
            los.objects
                .values()
                .filter(|e| e.marked && !e.is_noscan)
                .map(|e| e.start)
                .collect()
        };
        for large_object_addr in live_large_objects {
            unsafe {
                scan_object_slots(large_object_addr, 0, usize::MAX, false, |slot| match slot {
                    SlotRef::Word(w) => fixup.fixup_word(w),
                    SlotRef::Value(v) => fixup.fixup_value(v),
                });
                visit_rust_instance_payload(large_object_addr, &mut fixup, None);
            }
        }

        // Reset all evacuated blocks to `Free`!
        let spaces = heap.spaces_mut(stw);
        for &idx in &evac_candidates {
            spaces.immix.block_mut(idx).reset_to_free();
            spaces.immix.free_blocks.push(idx);
        }
        spaces.immix.total_defrag_blocks += defrag_blocks_evacuated as u64;
    }

    // 7. Classify & sweep ALL Immix blocks immediately, sweep ALL unmarked LOS, clean all cards!
    let (old_live_bytes, old_committed_bytes) = {
        let spaces = heap.spaces_mut(stw);
        spaces.immix.scan_pool.reset_active();
        spaces.immix.scan_pool.recyclable.clear();
        spaces.immix.noscan_pool.reset_active();
        spaces.immix.noscan_pool.recyclable.clear();
        spaces.immix.free_blocks.clear();

        let mut total_old_live = 0usize;
        for idx in 0..spaces.immix.blocks.len() {
            if spaces.immix.blocks[idx].live_bytes == 0 {
                spaces.immix.blocks[idx].reset_to_free();
                spaces.immix.free_blocks.push(idx);
            } else {
                total_old_live += spaces.immix.blocks[idx].live_bytes as usize;
                if spaces.immix.blocks[idx].has_free_lines() {
                    #[cfg(feature = "gc_verifier")]
                    spaces.immix.blocks[idx].poison_free_lines();
                    spaces.immix.blocks[idx].state = BlockState::Recyclable;
                    if spaces.immix.blocks[idx].is_noscan {
                        spaces.immix.noscan_pool.recyclable.push(idx);
                    } else {
                        spaces.immix.scan_pool.recyclable.push(idx);
                    }
                } else {
                    spaces.immix.blocks[idx].state = BlockState::Full;
                }
            }
        }
        spaces.immix.live_bytes_after_major = total_old_live;
        spaces.immix.bytes_promoted_since_major = 0;
        spaces.immix.release_surplus_free_pages(&heap.va);

        // Clean ALL committed Old-Gen cards to `CARD_CLEAN` (zero Nursery pointers exist!).
        let committed = spaces.immix.committed_bytes();
        let ranges = spaces.immix.committed_ranges();
        let _ = spaces;
        for range in ranges {
            heap.cards
                .clean_range(stw, range.base.as_usize(), range.end.as_usize());
        }
        (total_old_live, committed)
    };

    let (_freed_large_objects, large_object_live_bytes) = {
        let mut los = heap.large_object_space.lock().unwrap();
        let res = los.sweep_unmarked(stw, &heap.va, &heap.cards);
        // Clean cards of all surviving LOS objects (zero Nursery pointers exist!).
        for entry in los.objects.values() {
            heap.cards
                .clean_range(stw, entry.start, entry.start + entry.mapped_len);
        }
        res
    };
    major_budget_guard.finish(old_committed_bytes >> crate::immix::IMMIX_BLOCK_SHIFT);
    heap.large_object_bytes_since_major
        .store(0, Ordering::Relaxed);

    // 8. Immediately retire & poison `from_slot` and queue extracted drops + STW-deferred
    // CoW `BytesObject` backing arcs for post-STW `in_native`.
    // (`replace_tracked_external_backings` in step 4 already computed exact live counts
    // excluding retired CoW arcs, so do not untrack them again here.)
    let _ = from_slot;
    #[cfg(feature = "gc_verifier")]
    heap.poison_nursery_slot(stw, from_slot);
    deferred_drops.extend(
        std::mem::take(&mut *heap.retired_cow_bytes.lock().unwrap())
            .into_iter()
            .map(DeferredDrop::BytesArc),
    );
    if !deferred_drops.is_empty() {
        outcome.pending_entombs.push(PendingEntombs {
            drops: deferred_drops,
        });
    }

    // 9. Publish clean empty Nursery (`to_slot`) & update next Major GC trigger!
    {
        let spaces = heap.spaces_mut(stw);
        spaces.active_slot = to_slot;
        spaces.nursery_size = to_size;
        spaces.age_mark = to_start;
        let total_old_and_large_objects = old_live_bytes + large_object_live_bytes;
        spaces.major_gc_trigger = (total_old_and_large_objects / 2).max(spaces.min_major_trigger);
        heap.major_gc_trigger
            .store(spaces.major_gc_trigger, Ordering::Release);
    }
    heap.publish_space_after_gc(stw, to_start, to_size, to_start, true);

    #[cfg(feature = "gc_verifier")]
    verify_immix_bitmaps_after_major(heap, stw);

    outcome.is_major = true;
    outcome.live_bytes = old_live_bytes + large_object_live_bytes;
    outcome.promoted_bytes += promoted_bytes;
    outcome.old_live_bytes = old_live_bytes;
    outcome.old_committed_bytes = old_committed_bytes;
    outcome.large_object_live_bytes = large_object_live_bytes;
    outcome.defrag_blocks_evacuated += defrag_blocks_evacuated;
    outcome
}

// ============================================================================
// `--features gc_verifier` Full-Heap Verification Passes
// ============================================================================

/// Walks EVERY live object in Old-Gen `scan_blocks` and LOS before Minor GC and
/// panics with full diagnostics if ANY Old→Young pointer sits on a clean (`0xFF`) card!
#[cfg(feature = "gc_verifier")]
fn verify_card_table_before_minor(heap: &Heap, _stw: &StwGuard<'_>) {
    let spaces = unsafe { &*heap.spaces.get() };
    let from_start = spaces.active_nursery_start();
    let from_end = spaces.active_nursery_end();

    let check_slot = |host_addr: usize, slot_addr: usize, target_addr: usize| {
        if target_addr >= from_start && target_addr < from_end {
            let card = heap.cards.get_card(slot_addr);
            if card != crate::card_table::CARD_DIRTY {
                let host_layout = unsafe {
                    ThinPtr::<Object>::from_addr(NonNull::new_unchecked(host_addr as *mut ()))
                        .as_ref()
                        .layout()
                };
                panic!(
                    "gc_verifier: MISSED WRITE BARRIER! Old->Young pointer in {host_layout:?} at host={host_addr:#x} slot={slot_addr:#x} -> young={target_addr:#x} has clean card={card:#04x}"
                );
            }
        }
    };

    for blk in &spaces.immix.blocks {
        if blk.is_noscan || matches!(blk.state, BlockState::Free | BlockState::Evacuating) {
            continue;
        }
        blk.for_each_live_object(|obj_addr| unsafe {
            scan_object_slots(obj_addr, 0, usize::MAX, false, |slot| match slot {
                SlotRef::Word(w) => check_slot(obj_addr, w as usize, *w),
                SlotRef::Value(v) => {
                    let val = *v;
                    if let Some(p) = val.as_ptr() {
                        check_slot(obj_addr, v as usize, p.addr().as_ptr() as usize);
                    }
                }
            });
        });
    }

    let los = heap.large_object_space.lock().unwrap();
    verify_large_object_cards(&los, check_slot);
}

#[cfg(feature = "gc_verifier")]
fn verify_large_object_cards(
    los: &LargeObjectSpace,
    mut check_slot: impl FnMut(usize, usize, usize),
) {
    for entry in los.objects.values() {
        if entry.is_noscan {
            continue;
        }
        let obj_addr = entry.start;
        unsafe {
            scan_object_slots(obj_addr, 0, usize::MAX, false, |slot| match slot {
                SlotRef::Word(w) => check_slot(obj_addr, w as usize, *w),
                SlotRef::Value(v) => {
                    let val = *v;
                    if let Some(p) = val.as_ptr() {
                        check_slot(obj_addr, v as usize, p.addr().as_ptr() as usize);
                    }
                }
            });
        }
    }
}

/// Verifies after every Major GC that `mark_bitmap == object_start_bitmap` and
/// every byte `[obj, obj + size)` of every live object lies inside marked lines!
#[cfg(feature = "gc_verifier")]
fn verify_immix_bitmaps_after_major(heap: &Heap, _stw: &StwGuard<'_>) {
    let spaces = unsafe { &*heap.spaces.get() };
    for blk in &spaces.immix.blocks {
        if blk.state == BlockState::Free {
            continue;
        }
        blk.for_each_live_object(|addr| {
            assert!(
                blk.is_marked(addr),
                "gc_verifier: live object at {addr:#x} in block {:#x} missing mark_bitmap bit",
                blk.start_addr
            );
            let size = unsafe { object_byte_size(addr) };
            assert!(
                addr + size <= blk.end_addr(),
                "gc_verifier: object at {addr:#x} size={size} overflows block {:#x}",
                blk.start_addr
            );
            let first_l = (addr - blk.start_addr) >> crate::immix::IMMIX_LINE_SHIFT;
            let last_l = (addr + size - 1 - blk.start_addr) >> crate::immix::IMMIX_LINE_SHIFT;
            let unmarked = (first_l..=last_l).find(|&l| blk.line_mark_table[l] != 1);
            assert_eq!(
                unmarked, None,
                "gc_verifier: object at {addr:#x} size={size} touches an unmarked line"
            );
        });
    }
}
