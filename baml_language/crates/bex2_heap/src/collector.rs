//! Stop-The-World Generational Immix (`GenImmix`) + Large Object Space (LOS) +
//! 512-byte Conditional Card Table collector built on `bex2_heap_types`:
//!
//! - **Minor GC (`GcMode::Minor`)**: Age-Mark Semi-Space Nursery Cheney copy +
//!   512B dirty-card scanning over Old-Gen `scan_blocks` & LOS + promotion of
//!   aged survivors (`addr < age_mark`) into Immix `scan_blocks`/`noscan_blocks`
//!   + young-only `droppable_objects` & `cleanup_instances` sweep.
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
    fmt::Write as _,
    ptr::{self, NonNull},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[cfg(feature = "checks")]
use bex2_heap_types::ValueHeaderFlags;
use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, BigIntObject, BoundMethodObject, BytesObject, CellObject,
    ClassObject, ClosureObject, EnumVariantObject, FutureObject, HostClosureObject,
    ImplRuleTableObject, InstanceObject, MapEntriesObject, MapEntry, MapIndexObject, MapObject,
    Object, ObjectHeader, ObjectHeaderFlags, ObjectLayout, RealizedFunctionObject,
    RustInstanceData, RustInstanceObject, SmallStringObject, StringObject, StringSliceObject,
    ThinArc, ThinPtr, TombstoneObject, TupleObject, TypeObject, Value, write_header,
};

use crate::large_object_space::LargeObjectEntry;
#[cfg(feature = "gc_verifier")]
use crate::large_object_space::LargeObjectSpace;
use crate::{
    card_table::CARD_SIZE,
    heap::{Heap, is_noscan_layout},
    immix::{
        BlockIndexer, BlockState, DEFRAG_BUDGET_BYTES, DEFRAG_LIVE_THRESHOLD, IMMIX_BLOCK_SIZE,
        ImmixBlockMeta, LabTail, PromotionLab,
    },
    layout::{
        ARRAY_STORAGE_DATA_OFFSET, INSTANCE_SLOTS_OFFSET, MAP_ENTRIES_RECORDS_OFFSET,
        TUPLE_DATA_OFFSET, VALUE_ALIGN, WORD_SIZE, prefix_mut,
    },
    par::{Deferred, Grey},
    proofs::StwGuard,
    stack_maps::{AnchorSegment, ROOT_IS_VALUE, STACK_MAP_VALUE, StackMaps},
};

const _: () = assert!(std::mem::size_of::<Option<ThinPtr<Object>>>() == WORD_SIZE);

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
#[allow(dead_code)]
enum DeferredDrop {
    String(StringObject),
    StringSlice(StringSliceObject),
    Bytes(BytesObject),
    BytesArc(ThinArc<[u8]>),
    Type(TypeObject),
    RustInstance(RustInstanceData),
    HostClosureHandle(ThinArc<()>),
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
/// function on that thread can hold a lock that it waits for. Nothing waits for
/// them, not even `collect_garbage`: a `Drop` that waits for a lock held by a
/// suspended task only finishes if another worker runs that task, so with one
/// worker (or on wasm) it hangs the program.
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

/// The parts of a collection timed separately, in `[bex2-gc …]` line order.
pub const GC_PHASES: [&str; 7] = [
    "setup", "roots", "cards", "trace", "final", "sweep", "defrag",
];

#[derive(Clone, Copy)]
enum Phase {
    Setup,
    Roots,
    Cards,
    Trace,
    Final,
    Sweep,
    Defrag,
}

/// Charges the time between two laps to a [`Phase`] of a [`CollectOutcome`].
struct PhaseClock {
    clock: crate::clock::CapturedClock,
    last: Option<u64>,
}

impl PhaseClock {
    fn start() -> Self {
        let clock = crate::clock::capture_clock();
        Self {
            clock,
            last: clock.now(),
        }
    }

    fn lap(&mut self, outcome: &mut CollectOutcome, phase: Phase) {
        let now = self.clock.now();
        if let (Some(last), Some(now)) = (self.last, now) {
            outcome.phase_ns[phase as usize] += now.saturating_sub(last);
        }
        self.last = now;
    }
}

/// Result of [`collect_stop_the_world`], consumed **after** resuming mutators.
pub struct CollectOutcome {
    pub pending_entombs: Vec<PendingEntombs>,
    pub revived_cleanup_count: usize,
    pub live_bytes: usize,
    pub is_major: bool,
    pub promoted_bytes: usize,
    pub old_live_bytes: usize,
    pub old_committed_bytes: usize,
    pub large_object_live_bytes: usize,
    pub dirty_cards_scanned: usize,
    /// Objects a Minor collection copied or promoted; 0 for a Major one.
    pub survivor_objects: usize,
    pub defrag_blocks_evacuated: usize,
    /// `true` when Minor GC kept aged Nursery survivors in `to-space` because
    /// Old-Gen had no remaining budget before sweeping dead LOS/Old-Gen chunks.
    deferred_promotion: bool,
    pub pause_ns: u64,
    /// Time per [`GC_PHASES`] entry; a minor collection escalated to a major adds both.
    pub phase_ns: [u64; GC_PHASES.len()],
    /// Most workers a parallel phase of this collection used; 0 if it ran serially.
    pub gc_threads_used: usize,
    /// Time parallel workers spent waiting for work, summed over workers.
    pub gc_idle_ns: u64,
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

    /// Emits and consumes the formatted stats line outside STW (see
    /// [`crate::set_gc_stats_sink`]).
    pub fn print_stats_line(&mut self) {
        if let Some(line) = self.stats_line.take() {
            crate::clock::emit_gc_stats(&line);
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

/// Runs a Stop-The-World full collection (`GcMode::Major`) across all mutators,
/// registered `PackageArena`s, and extra root visitors.
pub unsafe fn collect_stop_the_world(
    heap: &Heap,
    roots: &StopTheWorldRoots<'_>,
    needed: usize,
) -> CollectOutcome {
    let mut stw = unsafe { StwGuard::new() };
    collect_stop_the_world_with_mode(heap, &mut stw, roots, needed, GcMode::Major)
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
    let cpu0 = crate::clock::gc_stats_enabled()
        .then(|| crate::par::thread_cpu_ns() + crate::par::helper_cpu_ns());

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
                revived_cleanup_count: 0,
                live_bytes: 0,
                is_major: true,
                promoted_bytes: 0,
                old_live_bytes: 0,
                old_committed_bytes: 0,
                large_object_live_bytes: 0,
                dirty_cards_scanned: 0,
                survivor_objects: 0,
                defrag_blocks_evacuated: 0,
                deferred_promotion: false,
                pause_ns: 0,
                phase_ns: [0; GC_PHASES.len()],
                gc_threads_used: 0,
                gc_idle_ns: 0,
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

    if crate::clock::gc_stats_enabled() {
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
        if let Some(line) = &mut outcome.stats_line {
            for (name, ns) in GC_PHASES.iter().zip(outcome.phase_ns) {
                let _ = write!(line, " {name}_ns={ns}");
            }
            let _ = write!(
                line,
                " threads={} objs={} idle_ns={} cpu_ns={}",
                outcome.gc_threads_used,
                outcome.survivor_objects,
                outcome.gc_idle_ns,
                cpu0.map_or(0, |c| {
                    (crate::par::thread_cpu_ns() + crate::par::helper_cpu_ns()).saturating_sub(c)
                })
            );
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
        assert!(
            !val.is_omitted(),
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
        | DeferredDrop::HostClosureHandle(_) => None,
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
    /// Objects copied or promoted.
    objects: usize,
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

        self.objects += 1;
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
    /// dirtying those cards automatically!). Stops early, returning `true`,
    /// once `handoff_at` objects have been copied and work is left.
    unsafe fn drain_queues(&mut self, nursery_scan_ptr: &mut usize, handoff_at: usize) -> bool {
        loop {
            let mut did_work = false;
            while *nursery_scan_ptr < self.to_alloc {
                if self.objects >= handoff_at {
                    return true;
                }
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
                if self.objects >= handoff_at {
                    self.promoted_scan_queue.push(old_obj);
                    return true;
                }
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
                return false;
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
    let mut phases = PhaseClock::start();
    #[cfg(feature = "gc_verifier")]
    verify_card_table_before_minor(heap, stw);

    let mut outcome = CollectOutcome {
        pending_entombs: Vec::new(),
        revived_cleanup_count: 0,
        live_bytes: 0,
        is_major: false,
        promoted_bytes: 0,
        old_live_bytes: 0,
        old_committed_bytes: 0,
        large_object_live_bytes: 0,
        dirty_cards_scanned: 0,
        survivor_objects: 0,
        defrag_blocks_evacuated: 0,
        deferred_promotion: false,
        pause_ns: 0,
        phase_ns: [0; GC_PHASES.len()],
        gc_threads_used: 0,
        gc_idle_ns: 0,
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

    // A Minor collection starts serial and hands the rest of its work to the
    // pool once it has copied `PAR_MINOR_HANDOFF_OBJECTS`. It runs in
    // parallel from the start (cards included: card scanning cannot change
    // hands midway) after a Minor collection that kept that many objects, with
    // many dirty cards, or under `par_always`. A wrong guess costs a small
    // collection the pool's wake-up; a big one that follows a small one still
    // hands off. Either way the thread count follows the expected work
    // (`sized_workers`).
    let max_workers = phase_workers(heap, true);
    let last_objects = heap.spaces_mut(stw).last_minor_survivor_objects;
    let workers = if max_workers == 0 || heap.par_always() {
        max_workers
    } else {
        let mut want = 0;
        if last_objects >= PAR_MINOR_HANDOFF_OBJECTS {
            want = last_objects / PAR_MINOR_OBJECTS_PER_WORKER;
        }
        if want < max_workers {
            let cards = dirty_card_count(heap, stw)
                .unwrap_or_else(|| heap.spaces_mut(stw).last_minor_dirty_cards);
            if cards >= PAR_MINOR_MIN_DIRTY_CARDS {
                want = want.max(cards / PAR_MINOR_CARDS_PER_WORKER);
            }
        }
        if want == 0 {
            0
        } else {
            sized_workers(max_workers, want)
        }
    };
    phases.lap(&mut outcome, Phase::Setup);
    let par = if workers > 0 {
        par_minor(
            heap,
            stw,
            roots,
            from_start,
            from_end,
            age_mark,
            to_start,
            to_start + to_size,
            workers,
            ParStart::Roots,
        )
    } else {
        None
    };

    let mut copier = MinorCopier {
        heap,
        stw,
        from_start,
        from_end,
        age_mark,
        to_start,
        to_end: to_start + to_size,
        to_alloc: par.as_ref().map_or(to_start, |p| p.to_top),
        promoted_bytes: par.as_ref().map_or(0, |p| p.promoted_bytes),
        objects: par.as_ref().map_or(0, |p| p.objects),
        deferred_promotion: false,
        promoted_scan_queue: Vec::new(),
    };
    let mut nursery_scan_ptr = copier.to_alloc;
    if let Some(p) = &par {
        outcome.dirty_cards_scanned = p.dirty_cards_scanned;
        outcome.gc_threads_used = workers;
        outcome.gc_idle_ns += p.idle_ns;
        phases.lap(&mut outcome, Phase::Trace);
    } else {
        // 1. Scan all GC roots (PackageArena, Mutators, Runtime globals, dirty Scheduler tasks, FinalizerQueue).
        walk_all_roots(heap, roots, &mut copier);
        phases.lap(&mut outcome, Phase::Roots);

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
                            scan_object_slots(
                                large_object_start,
                                card_start,
                                card_end,
                                true,
                                |slot| match slot {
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
                                },
                            );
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
                let next_count =
                    (prev & bex2_heap_types::TRACE_PAYLOAD_DIRTY_MASK).saturating_sub(1);
                payload.gc_nursery_dirty().store(
                    (prev & bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT) | next_count,
                    Ordering::Relaxed,
                );
                next_count > 0
            });
        }

        phases.lap(&mut outcome, Phase::Cards);
        // 3. Drain Cheney BFS & newly promoted Old-Gen objects, handing the
        // rest to the pool if this turns out to be a big collection.
        let handoff_at = if max_workers > 0 {
            PAR_MINOR_HANDOFF_OBJECTS
        } else {
            usize::MAX
        };
        if unsafe { copier.drain_queues(&mut nursery_scan_ptr, handoff_at) } {
            let MinorCopier {
                to_alloc,
                mut promoted_bytes,
                mut objects,
                deferred_promotion,
                mut promoted_scan_queue,
                ..
            } = copier;
            // At least what it has copied so far is still to come, as a guess.
            let workers = sized_workers(
                max_workers,
                last_objects.max(objects) / PAR_MINOR_OBJECTS_PER_WORKER,
            );
            let par = par_minor(
                heap,
                stw,
                roots,
                from_start,
                from_end,
                age_mark,
                to_start,
                to_start + to_size,
                workers,
                ParStart::Handoff {
                    to_top: to_alloc,
                    unscanned: (nursery_scan_ptr, to_alloc),
                    promoted: &mut promoted_scan_queue,
                },
            );
            let to_alloc = par.as_ref().map_or(to_alloc, |p| {
                promoted_bytes += p.promoted_bytes;
                objects += p.objects;
                outcome.gc_threads_used = workers;
                outcome.gc_idle_ns += p.idle_ns;
                nursery_scan_ptr = p.to_top;
                p.to_top
            });
            copier = MinorCopier {
                heap,
                stw,
                from_start,
                from_end,
                age_mark,
                to_start,
                to_end: to_start + to_size,
                to_alloc,
                promoted_bytes,
                objects,
                deferred_promotion,
                promoted_scan_queue,
            };
            // Nothing is left after the pool; without a reserve for it, the rest.
            unsafe { copier.drain_queues(&mut nursery_scan_ptr, usize::MAX) };
        }
        phases.lap(&mut outcome, Phase::Trace);
        outcome.dirty_cards_scanned = dirty_cards_scanned;
    }

    // 4. Revive unreachable `young_cleanup_instances` (`old_cleanup_instances` untouched!).
    {
        let mut young_cu = heap.young_cleanup_instances.lock().unwrap();
        let mut old_cu = heap.old_cleanup_instances.lock().unwrap();
        let mut surviving_young = Vec::new();
        let mut dead_cleanups: Vec<(u32, usize)> = Vec::new();
        for old_ptr in young_cu.drain(..) {
            let addr = old_ptr.addr().as_ptr() as usize;
            if addr >= from_start && addr < from_end {
                if let Some(fwd) = unsafe { read_forwarded(addr) } {
                    if !unsafe { fwd.as_ref() }
                        .flags()
                        .contains(ObjectHeaderFlags::CLEANED_UP)
                    {
                        let inst = unsafe { fwd.cast::<InstanceObject>() };
                        if copier.in_to(fwd.addr().as_ptr() as usize) {
                            surviving_young.push(inst);
                        } else {
                            old_cu.push(inst);
                        }
                    }
                } else if !unsafe { old_ptr.cast::<Object>().as_ref() }
                    .flags()
                    .contains(ObjectHeaderFlags::CLEANED_UP)
                {
                    let class = unsafe { *old_ptr.as_ref().class() };
                    let real_class = unsafe { resolve_class_ptr(class, from_start, from_end) };
                    if let Some(idx) = unsafe { real_class.as_ref().cleanup().get() } {
                        dead_cleanups.push((idx, addr));
                    }
                }
            } else if !unsafe { old_ptr.cast::<Object>().as_ref() }
                .flags()
                .contains(ObjectHeaderFlags::CLEANED_UP)
            {
                old_cu.push(old_ptr);
            }
        }
        *young_cu = surviving_young;
        drop(old_cu);
        drop(young_cu);

        for (cleanup_method_index, addr) in dead_cleanups {
            let new_addr = unsafe { copier.scavenge_object(addr) };
            let inst_ptr = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(new_addr as *mut ()))
            };
            heap.finalizer_queue
                .push_stw(copier.stw, inst_ptr, cleanup_method_index);
            outcome.revived_cleanup_count += 1;
        }
        unsafe { copier.drain_queues(&mut nursery_scan_ptr, usize::MAX) };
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

    phases.lap(&mut outcome, Phase::Final);
    let young_live = copier.to_alloc.saturating_sub(to_start);
    let promoted_bytes = copier.promoted_bytes;
    let survivor_objects = copier.objects;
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
        spaces.last_minor_survivor_objects = survivor_objects;
        spaces.last_minor_dirty_cards = outcome.dirty_cards_scanned;
        let old_live =
            spaces.immix.live_bytes_after_major + spaces.immix.bytes_promoted_since_major;
        let old_committed = spaces.immix.committed_bytes();
        let large_object_live = heap.large_object_space.lock().unwrap().total_live_bytes();
        (old_live, old_committed, large_object_live)
    };

    heap.publish_space_after_gc(stw, to_start, to_size, to_start + young_live, false);

    outcome.live_bytes = young_live + old_live + large_object_live;
    outcome.promoted_bytes = promoted_bytes;
    outcome.survivor_objects = survivor_objects;
    outcome.old_live_bytes = old_live;
    outcome.old_committed_bytes = old_committed;
    outcome.large_object_live_bytes = large_object_live;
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

// ============================================================================
// Parallel collection (`BAML_GC_THREADS`): shared pieces and Major marking
// ============================================================================

/// A pointer the workers of one parallel phase share; the phase's join keeps
/// what it points at alive and in place.
#[derive(Clone, Copy)]
struct SharedPtr<T>(*mut T);
// SAFETY: see the type's doc: workers only use it while the phase runs, and
// each piece of what it points at is written by one worker or atomically.
unsafe impl<T> Send for SharedPtr<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for SharedPtr<T> {}

/// Old live bytes above which a Major collection wakes the worker pool. In
/// gcbench (`configs/parallel.toml`, forced parallel) 2 and 4 threads won at
/// every size measured, down to 1-2 MB (7.1 ms serial, 3.4 ms on 4 threads);
/// below 1 MiB there is no data.
const PAR_MAJOR_MIN_OLD_BYTES: usize = 1024 * 1024;
/// Objects a serial Minor collection copies before it hands the rest of its
/// work to the pool. Deciding within the collection, not from the last one,
/// keeps small collections serial however their sizes alternate. Measured
/// with gcbench (`configs/parallel.toml`, 4 threads, minor GC time against
/// serial): at 8K-32K binary-trees' 32.8K-object collections handed off with
/// too little left and lost (1.06-1.13x); at 64K the big collections
/// (126K-280K objects) kept a third of their work serial (splay 0.77x
/// against 0.62x); at 40K neither (binary-trees 1.01x, splay 0.62x,
/// allocation 0.49x).
const PAR_MINOR_HANDOFF_OBJECTS: usize = 40 * 1024;
/// Dirty cards (counted before the collection starts) above which a Minor
/// collection runs in parallel from its roots, scanning cards in parallel.
/// Not the Old-Gen block count: a big Old-Gen with few dirty cards is quick
/// to scan. In gcbench parallel won on every card-heavy collection (822 to
/// 25K cards), and a card costs about 13 objects' copying serially (0.17
/// against 0.013 us).
/// shortcut: no gcbench workload has many dirty cards and few survivors, so
/// the value is derived, not measured; add one if this decides real programs.
const PAR_MINOR_MIN_DIRTY_CARDS: usize = 4096;

/// Most workers for a parallel phase: the configured count when there is
/// enough work and at least two threads, else 0 to run the serial collector
/// (the parallel code costs more than it saves on a small collection, and on
/// one thread). `par_always` overrides both.
fn phase_workers(heap: &Heap, enough_work: bool) -> usize {
    match heap.gc_threads() {
        n if heap.par_always() || (enough_work && n >= 2) => n,
        _ => 0,
    }
}

/// Work per thread when a collection picks its thread count: objects
/// expected (Minor), dirty cards (Minor), and old live bytes (Major). Idle
/// threads cost little since they sleep, so these only keep a collection
/// just past its threshold from waking every thread: twice the work of the
/// threshold gets 4 threads.
/// shortcut: half each threshold, not measured; measure if a collection's
/// thread count matters on machines with many cores.
const PAR_MINOR_OBJECTS_PER_WORKER: usize = PAR_MINOR_HANDOFF_OBJECTS / 2;
const PAR_MINOR_CARDS_PER_WORKER: usize = PAR_MINOR_MIN_DIRTY_CARDS / 2;
const PAR_MAJOR_BYTES_PER_WORKER: usize = PAR_MAJOR_MIN_OLD_BYTES / 2;

/// `want` workers, at least 2 and at most `max` (`max` itself below 2).
fn sized_workers(max: usize, want: usize) -> usize {
    if max < 2 { max } else { want.clamp(2, max) }
}

/// Old-Gen blocks whose dirty cards a Minor collection scans.
fn card_scan_blocks(heap: &Heap, stw: &mut StwGuard<'_>) -> Vec<usize> {
    let blocks = &heap.spaces_mut(stw).immix.blocks;
    (0..blocks.len())
        .filter(|&i| {
            !blocks[i].is_noscan
                && !matches!(blocks[i].state, BlockState::Free | BlockState::Evacuating)
        })
        .collect()
}

/// Most heap bytes whose cards `dirty_card_count` walks. The walk costs as
/// much as the serial card scan it decides about: on a 1 GiB heap (BAML in
/// BAML's checker) 150 us, 40% more time for its many small Minor
/// collections. 128 MiB bounds it to about 20 us.
const PAR_MINOR_COUNT_MAX_BYTES: usize = 128 * 1024 * 1024;

/// Dirty cards a Minor collection would scan (Old-Gen scan blocks and
/// non-`noscan` large objects): a pass over the card table, 64 bytes a block.
/// `None` past `PAR_MINOR_COUNT_MAX_BYTES` of heap.
fn dirty_card_count(heap: &Heap, stw: &mut StwGuard<'_>) -> Option<usize> {
    // Every block, not only those to scan: listing those is a walk too.
    let block_bytes = heap.spaces_mut(stw).immix.blocks.len() * IMMIX_BLOCK_SIZE;
    let los = heap.large_object_space.lock().unwrap();
    let los_objects = || los.objects.values().filter(|e| !e.is_noscan);
    if block_bytes + los_objects().map(|e| e.obj_size).sum::<usize>() > PAR_MINOR_COUNT_MAX_BYTES {
        return None;
    }
    let blocks = card_scan_blocks(heap, stw);
    let mut n = 0;
    for blk in blocks {
        let start = heap.spaces_mut(stw).immix.blocks[blk].start_addr;
        heap.cards
            .for_each_dirty_card_in(stw, start, start + IMMIX_BLOCK_SIZE, |_| n += 1);
    }
    for e in los_objects() {
        heap.cards
            .for_each_dirty_card_in(stw, e.start, e.start + e.obj_size, |_| n += 1);
    }
    Some(n)
}

/// The large objects' claim-size pieces, for workers to claim one at a time:
/// object start, piece range. Cut at absolute multiples of the claim size (a
/// card multiple), so no two pieces share a card.
fn large_object_pieces<'e>(
    objects: impl Iterator<Item = &'e LargeObjectEntry>,
) -> Vec<(usize, usize, usize)> {
    let mut pieces = Vec::new();
    for e in objects {
        let (mut lo, end) = (e.start, e.start + e.obj_size);
        while lo < end {
            let hi =
                ((lo / LARGE_OBJECT_BYTES_PER_CLAIM + 1) * LARGE_OBJECT_BYTES_PER_CLAIM).min(end);
            pieces.push((e.start, lo, hi));
            lo = hi;
        }
    }
    pieces
}

/// Freed large objects whose pages one worker releases at a time.
const RELEASED_EXTENTS_PER_CLAIM: usize = 32;

/// Returns freed large objects' physical pages to the OS, on the Major
/// collection's `workers`: one `madvise` each, together 4-6 ms of the
/// largest pauses of BAML in BAML's checker (4,300 objects, 113 MiB).
fn release_large_extents(heap: &Heap, extents: &[(usize, usize)], workers: usize) {
    let next = AtomicUsize::new(0);
    crate::par::run(workers.max(1), &|_| loop {
        let first = next.fetch_add(RELEASED_EXTENTS_PER_CLAIM, Ordering::Relaxed);
        let Some(claim) =
            extents.get(first..(first + RELEASED_EXTENTS_PER_CLAIM).min(extents.len()))
        else {
            break;
        };
        for &(start, len) in claim {
            heap.va.va.release_physical_pages(start, len);
        }
    });
}

/// How a parallel Minor collection starts.
enum ParStart<'q> {
    /// From the roots, scanning dirty cards in parallel (steps 1-3).
    Roots,
    /// From where the serial copier stopped after roots, cards and step 2b:
    /// its to-space top, the copies it has not scanned, and its promoted
    /// objects still to scan (taken only if the collection goes ahead).
    Handoff {
        to_top: usize,
        unscanned: (usize, usize),
        promoted: &'q mut Vec<usize>,
    },
}

/// Nursery bytes in use: the most one collection can copy or promote.
fn nursery_used(heap: &Heap, from_start: usize, from_end: usize) -> usize {
    heap.bump
        .load(Ordering::Acquire)
        .clamp(from_start, from_end)
        - from_start
}

/// Promotion blocks to reserve for `bytes` of survivors: a block is retired
/// only when an object (at most 8 KiB, a quarter block) did not fit, so each
/// retired block holds at least three quarters of its size; plus the two
/// blocks each worker may hold partly filled.
fn promotion_reserve_blocks(bytes: usize, workers: usize) -> usize {
    (bytes * 4 / 3).div_ceil(IMMIX_BLOCK_SIZE) + 2 * workers + 2
}

/// Whether the object's Rust payload must be traced (on the collecting
/// thread only: it runs generated code and records dirty payloads).
unsafe fn has_traced_payload(addr: usize) -> bool {
    let obj_ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    if unsafe { obj_ptr.as_ref() }.layout() != ObjectLayout::RustInstance {
        return false;
    }
    let ri = unsafe { obj_ptr.cast::<RustInstanceObject>().as_ref() };
    let payload = ri.payload();
    payload.vtable().is_some_and(|vt| vt.traced.is_some()) && !payload.data().is_null()
}

/// Copies a claimed object to `dst` and publishes the move.
unsafe fn copy_and_publish(obj: ThinPtr<Object>, dst: usize, size: usize) {
    unsafe {
        ptr::copy_nonoverlapping(obj.addr().as_ptr() as *const u8, dst as *mut u8, size);
        obj.publish_forwarding(ThinPtr::<Object>::from_addr(NonNull::new_unchecked(
            dst as *mut (),
        )));
    }
}

/// Clears an array's dead storage slots `[len, cap)` (what `scan_object_slots`
/// does with `clear_array_tails`), if `addr` is an array and `may_clear` allows
/// it for the storage's address. Does nothing to a storage already moved.
unsafe fn clear_array_tail(addr: usize, may_clear: impl FnOnce(usize) -> bool) {
    let obj_ptr = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
    if unsafe { obj_ptr.as_ref() }.layout() != ObjectLayout::Array {
        return;
    }
    unsafe {
        let arr = addr as *mut ArrayObject;
        let storage = (*arr).ptr;
        if !may_clear(storage.addr().as_ptr() as usize)
            || storage.cast::<Object>().as_ref().layout() != ObjectLayout::ArrayStorage
        {
            return;
        }
        #[allow(clippy::cast_possible_truncation)]
        let len = (*arr).len as usize;
        #[allow(clippy::cast_possible_truncation)]
        let cap = *storage.as_ref().capacity() as usize;
        if len < cap {
            for slot in &mut storage.as_mut().data_mut()[len..cap] {
                *slot.get_mut() = Value::NULL;
            }
        }
    }
}

/// What every worker of a parallel Major marking shares.
struct ParMajor<'a, 's> {
    heap: &'a Heap,
    stw: &'a StwGuard<'s>,
    from_start: usize,
    from_end: usize,
    blocks: SharedPtr<ImmixBlockMeta>,
    index: BlockIndexer,
    labs: Vec<Mutex<PromotionLab<'a>>>,
    payloads: Deferred,
}

impl<'a, 's> ParMajor<'a, 's> {
    /// Runs `f` on the collecting thread alone, between phases; returns the
    /// objects it found to scan.
    fn on_worker0(&self, f: impl FnOnce(&mut MajorWorker<'_, 'a, 's>)) -> Vec<usize> {
        let mut lab = self.labs[0].lock().unwrap();
        let mut w = MajorWorker {
            par: self,
            lab: &mut lab,
            grey: None,
            local: Vec::new(),
            payloads: Vec::new(),
        };
        f(&mut w);
        debug_assert!(w.payloads.is_empty(), "worker 0 traces payloads directly");
        w.local
    }
}

/// One worker of a parallel Major marking (or worker 0 alone, between phases,
/// when `grey` is `None`).
struct MajorWorker<'w, 'a, 's> {
    par: &'w ParMajor<'a, 's>,
    lab: &'w mut PromotionLab<'a>,
    grey: Option<&'w Grey>,
    local: Vec<usize>,
    payloads: Vec<usize>,
}

impl MajorWorker<'_, '_, '_> {
    #[inline]
    fn push(&mut self, addr: usize) {
        match self.grey {
            Some(grey) => grey.push(&mut self.local, addr),
            None => self.local.push(addr),
        }
    }

    /// [`MajorMarker::mark_or_promote`] for several threads at once.
    unsafe fn mark_or_promote(&mut self, addr: usize) -> usize {
        let par = self.par;
        if addr >= par.from_start && addr < par.from_end {
            let obj =
                unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
            if let Err(moved) = unsafe { obj.claim_forwarding() } {
                return moved.addr().as_ptr() as usize;
            }
            let layout = unsafe { obj.as_ref() }.layout();
            let size = unsafe { obj.as_ref() }.size_in_bytes();
            let is_noscan = is_noscan_layout(layout);
            let dst = self.lab.alloc(size, is_noscan);
            let meta = self.lab.block_of(dst);
            // Mark before publishing, so whoever finds the copy finds it marked;
            // `alloc` already counted its bytes (as `alloc_for_promotion` does).
            unsafe {
                let newly = ImmixBlockMeta::mark_object_shared(meta, dst, size);
                debug_assert!(newly);
                #[allow(clippy::cast_possible_truncation)]
                std::sync::atomic::AtomicU32::from_ptr(&raw mut (*meta).live_bytes)
                    .fetch_sub(size as u32, Ordering::Relaxed);
                copy_and_publish(obj, dst, size);
            }
            if !is_noscan {
                self.push(dst);
            }
            return dst;
        }
        if par.heap.in_old(addr) {
            let meta = unsafe { par.blocks.0.add(par.index.index(addr)) };
            let is_noscan = unsafe { (*meta).is_noscan };
            let size = unsafe { object_byte_size(addr) };
            if unsafe { ImmixBlockMeta::mark_object_shared(meta, addr, size) } && !is_noscan {
                self.push(addr);
            }
            return addr;
        }
        if par.heap.in_large_object_space(addr) {
            let marked = par
                .heap
                .large_object_space
                .lock()
                .unwrap()
                .mark_object(par.stw, addr);
            if marked == Some(false) {
                self.push(addr);
            }
            return addr;
        }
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
        parent: Option<usize>,
    ) {
        let val = unsafe { *slot };
        #[cfg(feature = "checks")]
        unsafe {
            validate_value_slot(slot, val, in_frame, origin, parent);
        }
        let _ = (in_frame, origin, parent);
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
            unsafe { *slot = Value::from_words([hdr_word, new_addr as u64]) };
        }
    }

    /// Scans one grey object. An array's dead tail is cleared before its
    /// storage pointer is visited: until then no other worker can reach the
    /// storage (each array has its own), so nobody scans it meanwhile.
    unsafe fn scan(&mut self, obj: usize) {
        unsafe {
            clear_array_tail(obj, |_| true);
            scan_object_slots(obj, 0, usize::MAX, false, |slot| match slot {
                SlotRef::Word(w) => self.visit_word_slot(w),
                SlotRef::Value(v) => self.visit_value_slot(v, false, "par_major_scan", Some(obj)),
            });
            if has_traced_payload(obj) {
                self.payloads.push(obj);
            }
        }
    }
}

impl RootVisitor for MajorWorker<'_, '_, '_> {
    unsafe fn visit_word(&mut self, slot: *mut usize) {
        unsafe { self.visit_word_slot(slot) };
    }

    unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool) {
        unsafe { self.visit_value_slot(slot, in_frame, "par_major_root", None) };
    }
}

/// Marks everything reachable from `roots` (step 2 of a Major collection)
/// with `workers` threads, promoting Nursery survivors. Returns the bytes
/// promoted, or `None` if the Old-Gen budget cannot hold the promotion
/// reserve (then the caller marks serially).
fn par_mark_major(
    heap: &Heap,
    stw: &mut StwGuard<'_>,
    roots: &StopTheWorldRoots<'_>,
    from_start: usize,
    from_end: usize,
    workers: usize,
) -> Option<(usize, u64)> {
    let reserve_count = promotion_reserve_blocks(nursery_used(heap, from_start, from_end), workers);
    let (reserve, blocks, index) = {
        let spaces = heap.spaces_mut(stw);
        let reserve = spaces
            .immix
            .take_free_blocks(reserve_count, &heap.va, &heap.cards)?;
        (
            reserve,
            spaces.immix.blocks.as_mut_ptr(),
            spaces.immix.block_indexer(),
        )
    };
    let reserve = Mutex::new(reserve);
    let mut idle_ns = 0;
    let promoted = {
        let par = ParMajor {
            heap,
            stw,
            from_start,
            from_end,
            blocks: SharedPtr(blocks),
            index,
            // SAFETY: `blocks` stays in place until the labs are finished below
            // (nothing commits chunks meanwhile), and the reserve hands each
            // block to one lab.
            labs: (0..workers)
                .map(|_| Mutex::new(unsafe { PromotionLab::new(blocks, &reserve) }))
                .collect(),
            payloads: Deferred::new(),
        };
        let mut seed = par.on_worker0(|w| walk_all_roots(heap, roots, w));
        loop {
            let grey = Grey::new(workers, std::mem::take(&mut seed));
            crate::par::run(workers, &|id| {
                let mut lab = par.labs[id].lock().unwrap();
                let mut w = MajorWorker {
                    par: &par,
                    lab: &mut lab,
                    grey: Some(&grey),
                    local: Vec::new(),
                    payloads: Vec::new(),
                };
                while let Some(obj) = grey.pop(&mut w.local) {
                    unsafe { w.scan(obj) };
                }
                par.payloads.extend(std::mem::take(&mut w.payloads));
            });
            idle_ns += grey.idle_ns();
            let pending = par.payloads.take();
            if pending.is_empty() {
                break;
            }
            seed = par.on_worker0(|w| {
                for &obj in &pending {
                    unsafe { visit_rust_instance_payload(obj, w, Some((heap, 0))) };
                }
            });
            if seed.is_empty() {
                break;
            }
        }
        let mut promoted = 0;
        for lab in par.labs {
            let (_full, _tails, bytes) = lab.into_inner().unwrap().finish();
            promoted += bytes;
        }
        promoted
    };
    let spaces = heap.spaces_mut(stw);
    spaces
        .immix
        .free_blocks
        .extend(reserve.into_inner().unwrap());
    spaces.immix.bytes_promoted_since_major += promoted;
    Some((promoted, idle_ns))
}

/// To-space bytes a minor-collection worker takes at a time.
const TO_SPACE_LAB_BYTES: usize = 32 * 1024;
/// Old-Gen blocks a worker claims at a time when scanning dirty cards.
const CARD_BLOCKS_PER_CLAIM: usize = 8;
/// Bytes of a large object a worker claims at a time when scanning its dirty
/// cards, so that one big array's cards are not all one worker's work. On an
/// M3 Pro (6 workers, old-gen-writes' 8 MiB array) the biggest pause was 1.7 ms
/// at 32-64 KiB, 2.1 ms at 256 KiB, 4.2 ms at 1 MiB and 8.9 ms unsplit.
const LARGE_OBJECT_BYTES_PER_CLAIM: usize = 64 * 1024;
const _: () = assert!(LARGE_OBJECT_BYTES_PER_CLAIM.is_multiple_of(CARD_SIZE));
/// Tag on a grey or payload entry: the object was promoted to Old-Gen.
const PROMOTED_TAG: usize = 1;

/// The spaces of a Minor collection, for a worker's own copy.
#[derive(Clone, Copy)]
struct SpaceBounds {
    from_start: usize,
    from_end: usize,
    to_start: usize,
    to_end: usize,
    age_mark: usize,
}

impl SpaceBounds {
    #[inline]
    fn in_to(&self, addr: usize) -> bool {
        addr >= self.to_start && addr < self.to_end
    }
}

/// What every worker of a parallel Minor collection shares.
struct ParMinor<'a, 's> {
    heap: &'a Heap,
    stw: &'a StwGuard<'s>,
    from_start: usize,
    from_end: usize,
    age_mark: usize,
    to_start: usize,
    to_end: usize,
    /// Next free to-space byte; workers take labs from here.
    to_top: AtomicUsize,
    /// Copies the serial copier left unscanned at a handoff, for worker 0.
    unscanned: Mutex<Option<(usize, usize)>>,
    blocks: SharedPtr<ImmixBlockMeta>,
    /// Old-Gen scan blocks whose dirty cards to scan, fixed before anything is promoted.
    card_blocks: Vec<usize>,
    card_next: AtomicUsize,
    /// Pieces of large objects to scan the dirty cards of: object start, piece range.
    large_objects: Vec<(usize, usize, usize)>,
    large_next: AtomicUsize,
    cards_scanned: AtomicUsize,
    /// Objects copied or promoted, summed from every worker.
    objects: AtomicUsize,
    labs: Vec<Mutex<PromotionLab<'a>>>,
    payloads: Deferred,
}

impl<'a, 's> ParMinor<'a, 's> {
    fn on_worker0(&self, f: impl FnOnce(&mut MinorWorker<'_, 'a, 's>)) -> Vec<usize> {
        let mut lab = self.labs[0].lock().unwrap();
        let mut w = MinorWorker::new(self, &mut lab, None);
        f(&mut w);
        debug_assert!(w.payloads.is_empty(), "worker 0 traces payloads directly");
        w.into_seed()
    }
}

/// One worker of a parallel Minor collection. Its to-space copies are
/// scanned in place, Cheney style, from `to_scan` in its current to-space lab
/// and from `ranges` left in earlier labs; promoted copies go on `local`.
struct MinorWorker<'w, 'a, 's> {
    par: &'w ParMinor<'a, 's>,
    /// `par`'s space bounds, copied: read through `par` (which holds atomics,
    /// so the compiler cannot assume they stay put) they were reloaded after
    /// every slot written, about 7% more instructions per collection.
    bounds: SpaceBounds,
    lab: &'w mut PromotionLab<'a>,
    to_scan: usize,
    to_cursor: usize,
    to_limit: usize,
    /// Unscanned `[start, end)` of to-space labs this worker has left.
    ranges: Vec<(usize, usize)>,
    /// Copies scanned in place, to look for idle workers now and then.
    scanned: u32,
    /// Objects this worker copied or promoted, added to `ParMinor::objects` at the end.
    objects: usize,
    grey: Option<&'w Grey>,
    local: Vec<usize>,
    payloads: Vec<usize>,
}

impl<'w, 'a, 's> MinorWorker<'w, 'a, 's> {
    fn new(
        par: &'w ParMinor<'a, 's>,
        lab: &'w mut PromotionLab<'a>,
        grey: Option<&'w Grey>,
    ) -> Self {
        Self {
            par,
            bounds: SpaceBounds {
                from_start: par.from_start,
                from_end: par.from_end,
                to_start: par.to_start,
                to_end: par.to_end,
                age_mark: par.age_mark,
            },
            lab,
            to_scan: 0,
            to_cursor: 0,
            to_limit: 0,
            ranges: Vec::new(),
            scanned: 0,
            objects: 0,
            grey,
            local: Vec::new(),
            payloads: Vec::new(),
        }
    }

    #[inline]
    fn push(&mut self, entry: usize) {
        match self.grey {
            Some(grey) => grey.push(&mut self.local, entry),
            None => self.local.push(entry),
        }
    }

    #[inline]
    fn in_from(&self, addr: usize) -> bool {
        addr >= self.bounds.from_start && addr < self.bounds.from_end
    }

    /// Room for `size` bytes in to-space, or `None` when it is full.
    fn to_alloc(&mut self, size: usize) -> Option<usize> {
        if self.to_cursor + size <= self.to_limit {
            let addr = self.to_cursor;
            self.to_cursor += size;
            return Some(addr);
        }
        let mut top = self.par.to_top.load(Ordering::Relaxed);
        loop {
            let want = if top + TO_SPACE_LAB_BYTES.max(size) <= self.bounds.to_end {
                TO_SPACE_LAB_BYTES.max(size)
            } else if top + size <= self.bounds.to_end {
                size
            } else {
                return None;
            };
            match self.par.to_top.compare_exchange_weak(
                top,
                top + want,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    if self.to_scan < self.to_cursor {
                        self.ranges.push((self.to_scan, self.to_cursor));
                    }
                    self.to_scan = top;
                    self.to_cursor = top + size;
                    self.to_limit = top + want;
                    return Some(top);
                }
                Err(now) => top = now,
            }
        }
    }

    /// [`MinorCopier::scavenge_object`] for several threads at once.
    unsafe fn scavenge(&mut self, addr: usize) -> usize {
        let obj = unsafe { ThinPtr::<Object>::from_addr(NonNull::new_unchecked(addr as *mut ())) };
        if let Err(moved) = unsafe { obj.claim_forwarding() } {
            return moved.addr().as_ptr() as usize;
        }
        self.objects += 1;
        let layout = unsafe { obj.as_ref() }.layout();
        let size = unsafe { obj.as_ref() }.size_in_bytes();
        let is_noscan = is_noscan_layout(layout);
        let in_to = if addr < self.bounds.age_mark {
            None
        } else {
            self.to_alloc(size)
        };
        let (dst, entry) = match in_to {
            Some(dst) => (dst, dst),
            None => {
                let dst = self.lab.alloc(size, is_noscan);
                (dst, dst | PROMOTED_TAG)
            }
        };
        unsafe { copy_and_publish(obj, dst, size) };
        // A to-space copy is scanned where it lies (see `scan_own`).
        if !is_noscan && entry != dst {
            self.push(entry);
        }
        dst
    }

    /// Scans one of this worker's unscanned to-space copies; `false` if none is left.
    unsafe fn scan_own(&mut self) -> bool {
        if let Some((start, end)) = self.ranges.pop() {
            let size = unsafe { self.scan(start) };
            if start + size < end {
                self.ranges.push((start + size, end));
            }
        } else if self.to_scan < self.to_cursor {
            let cur = self.to_scan;
            let (mark, limit) = (self.ranges.len(), self.to_limit);
            let size = unsafe { self.scan(cur) };
            if self.to_limit == limit {
                self.to_scan = cur + size;
            } else {
                // The scan moved to a new lab, leaving `(cur, end)` at `mark`.
                self.ranges[mark].0 = cur + size;
                if self.ranges[mark].0 == self.ranges[mark].1 {
                    self.ranges.swap_remove(mark);
                }
            }
        } else {
            return false;
        }
        self.scanned = self.scanned.wrapping_add(1);
        if self.scanned.is_multiple_of(64)
            && let Some(grey) = self.grey
            && grey.hungry()
        {
            unsafe { self.donate(grey) };
        }
        true
    }

    /// Takes up to `max` unscanned to-space copies off this worker's own work.
    unsafe fn take_unscanned(&mut self, max: usize) -> Vec<usize> {
        let mut out = Vec::new();
        while out.len() < max {
            let (mut at, end, current) = if let Some((s, e)) = self.ranges.pop() {
                (s, e, false)
            } else if self.to_scan < self.to_cursor {
                (self.to_scan, self.to_cursor, true)
            } else {
                break;
            };
            while at < end && out.len() < max {
                out.push(at);
                at += unsafe { object_byte_size(at) };
            }
            if current {
                self.to_scan = at;
            } else if at < end {
                self.ranges.push((at, end));
            }
        }
        out
    }

    /// Gives a packet of unscanned copies to idle workers.
    #[cold]
    #[inline(never)]
    unsafe fn donate(&mut self, grey: &Grey) {
        let packet = unsafe { self.take_unscanned(crate::par::PACKET) };
        if !packet.is_empty() {
            grey.give(packet);
        }
    }

    /// Everything left to scan, as grey entries: for worker 0's serial
    /// phases, whose to-space lab is dropped when they end.
    fn into_seed(mut self) -> Vec<usize> {
        let mut seed = unsafe { self.take_unscanned(usize::MAX) };
        seed.append(&mut self.local);
        self.finish();
        seed
    }

    /// Ends this worker's part: returns its lab's unused end and adds up its count.
    fn finish(&mut self) {
        self.release_lab();
        self.par.objects.fetch_add(self.objects, Ordering::Relaxed);
        self.objects = 0;
    }

    /// Gives the unused end of this worker's to-space lab back if it is the
    /// last lab handed out, so it is neither wasted nor counted as live.
    /// shortcut: with several workers only the last lab's end comes back; the
    /// others' (up to 32 KiB each) stay holes that shrink the next Nursery's
    /// room and shift when collections run. Reuse them if gcbench shows the
    /// cost (binary-trees at 4 threads keeps about 2x serial's survivors).
    fn release_lab(&mut self) {
        let _ = self.par.to_top.compare_exchange(
            self.to_limit,
            self.to_cursor,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        self.to_limit = self.to_cursor;
    }

    /// Forwards a word slot; `true` if it now points into to-space.
    #[inline]
    unsafe fn forward_word(&mut self, slot: *mut usize) -> bool {
        let addr = unsafe { *slot };
        if addr == 0 || !self.in_from(addr) {
            return self.bounds.in_to(addr);
        }
        let new_addr = unsafe { self.scavenge(addr) };
        unsafe { *slot = new_addr };
        self.bounds.in_to(new_addr)
    }

    /// Forwards a `Value` slot; `true` if it now points into to-space.
    #[inline]
    unsafe fn forward_value(
        &mut self,
        slot: *mut Value,
        in_frame: bool,
        origin: &'static str,
        parent: Option<usize>,
    ) -> bool {
        let val = unsafe { *slot };
        #[cfg(feature = "checks")]
        unsafe {
            validate_value_slot(slot, val, in_frame, origin, parent);
        }
        let _ = (in_frame, origin, parent);
        if !val.is_object() {
            return false;
        }
        let [hdr_word, payload_word] = val.to_words();
        #[allow(clippy::cast_possible_truncation)]
        let addr = payload_word as usize;
        if addr == 0 || !self.in_from(addr) {
            return self.bounds.in_to(addr);
        }
        let new_addr = unsafe { self.scavenge(addr) };
        unsafe { *slot = Value::from_words([hdr_word, new_addr as u64]) };
        self.bounds.in_to(new_addr)
    }

    /// Scans a grey entry: a to-space copy, or a promoted object whose slots
    /// still pointing into the Nursery dirty their cards. A tail of storage in
    /// from-space is cleared before the array's storage pointer is visited:
    /// until then no other worker can reach it.
    /// shortcut: a dead tail in Old-Gen storage is left for the next Major
    /// collection (a card scan may be reading that storage).
    unsafe fn scan(&mut self, entry: usize) -> usize {
        let obj = entry & !PROMOTED_TAG;
        let heap = self.par.heap;
        unsafe {
            clear_array_tail(obj, |st| self.in_from(st));
            let promoted = entry & PROMOTED_TAG != 0;
            let size = scan_object_slots(obj, 0, usize::MAX, false, |slot| match slot {
                SlotRef::Word(w) => {
                    if self.forward_word(w) && promoted {
                        heap.dirty_card(w as usize);
                    }
                }
                SlotRef::Value(v) => {
                    if self.forward_value(v, false, "par_minor_scan", Some(obj)) && promoted {
                        heap.dirty_card(v as usize);
                    }
                }
            });
            if has_traced_payload(obj) {
                self.payloads.push(entry);
            }
            size
        }
    }

    /// Scans the dirty cards of one Old-Gen block (as step 2 of
    /// [`collect_minor_stw`]); only this worker touches its cards and metadata.
    unsafe fn scan_block_cards(&mut self, blk_idx: usize) {
        let par = self.par;
        let blk = unsafe { &*par.blocks.0.add(blk_idx) };
        let blk_start = blk.start_addr;
        let mut cards = 0;
        par.heap.cards.for_each_dirty_card_in(
            par.stw,
            blk_start,
            blk_start + IMMIX_BLOCK_SIZE,
            |card_start| {
                cards += 1;
                let card_end = card_start + CARD_SIZE;
                par.heap.cards.clean_card(par.stw, card_start);
                let mut still_has_young = false;
                let mut objs_in_card: [usize; 34] = [0; 34];
                let mut count = 0usize;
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
                for &obj_addr in &objs_in_card[..count] {
                    unsafe {
                        clear_array_tail(obj_addr, |st| self.in_from(st));
                        scan_object_slots(
                            obj_addr,
                            card_start,
                            card_end,
                            false,
                            |slot| match slot {
                                SlotRef::Word(w) => still_has_young |= self.forward_word(w),
                                SlotRef::Value(v) => {
                                    still_has_young |= self.forward_value(
                                        v,
                                        false,
                                        "par_minor_dirty_card_old",
                                        Some(obj_addr),
                                    );
                                }
                            },
                        );
                    }
                }
                if still_has_young {
                    par.heap.cards.mark_card_dirty_stw(par.stw, card_start);
                }
            },
        );
        par.cards_scanned.fetch_add(cards, Ordering::Relaxed);
    }

    /// Scans the dirty cards in `lo..hi` of the large object at `start`.
    unsafe fn scan_large_object_cards(&mut self, start: usize, lo: usize, hi: usize) {
        let par = self.par;
        let mut cards = 0;
        par.heap
            .cards
            .for_each_dirty_card_in(par.stw, lo, hi, |card_start| {
                cards += 1;
                let card_end = card_start + CARD_SIZE;
                par.heap.cards.clean_card(par.stw, card_start);
                let mut still_has_young = false;
                unsafe {
                    clear_array_tail(start, |st| self.in_from(st));
                    scan_object_slots(start, card_start, card_end, false, |slot| match slot {
                        SlotRef::Word(w) => still_has_young |= self.forward_word(w),
                        SlotRef::Value(v) => {
                            still_has_young |= self.forward_value(
                                v,
                                false,
                                "par_minor_dirty_card_los",
                                Some(start),
                            );
                        }
                    });
                }
                if still_has_young {
                    par.heap.cards.mark_card_dirty_stw(par.stw, card_start);
                }
            });
        par.cards_scanned.fetch_add(cards, Ordering::Relaxed);
    }
}

impl RootVisitor for MinorWorker<'_, '_, '_> {
    unsafe fn visit_word(&mut self, slot: *mut usize) {
        let _ = unsafe { self.forward_word(slot) };
    }

    unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool) {
        let _ = unsafe { self.forward_value(slot, in_frame, "par_minor_root", None) };
    }

    #[inline]
    fn is_minor_gc(&self) -> bool {
        true
    }

    #[inline]
    fn is_nursery_addr(&self, addr: usize) -> bool {
        self.par.heap.in_nursery(addr)
    }
}

/// What a parallel Minor collection leaves for the serial steps after it.
struct ParMinorOutcome {
    to_top: usize,
    promoted_bytes: usize,
    dirty_cards_scanned: usize,
    objects: usize,
    idle_ns: u64,
}

/// Steps 1-3 of a Minor collection (roots, dirty cards, traced payloads, and
/// copying everything they reach) with `workers` threads. `None` if the
/// Old-Gen budget cannot hold the promotion reserve (then the caller runs the
/// serial steps).
#[allow(clippy::too_many_arguments)]
fn par_minor(
    heap: &Heap,
    stw: &mut StwGuard<'_>,
    roots: &StopTheWorldRoots<'_>,
    from_start: usize,
    from_end: usize,
    age_mark: usize,
    to_start: usize,
    to_end: usize,
    workers: usize,
    start: ParStart<'_>,
) -> Option<ParMinorOutcome> {
    let from_roots = matches!(start, ParStart::Roots);
    // Fixed before anything is promoted, as the serial step 2 does.
    let mut card_blocks = if from_roots {
        card_scan_blocks(heap, stw)
    } else {
        Vec::new()
    };
    let reserve_count = promotion_reserve_blocks(nursery_used(heap, from_start, from_end), workers);
    let (reserve, blocks, mut tails) = {
        let spaces = heap.spaces_mut(stw);
        let reserve = spaces
            .immix
            .take_free_blocks(reserve_count, &heap.va, &heap.cards)?;
        let tails = std::mem::take(&mut spaces.immix.lab_tails);
        (reserve, spaces.immix.blocks.as_mut_ptr(), tails)
    };
    // Each lab resumes up to one scan and one noscan tail; the rest wait for a
    // collection with more workers. A resumed scan block's cards are scanned
    // by its own worker, as no other worker may read a block being filled.
    let mut resume: Vec<Vec<LabTail>> = vec![Vec::new(); workers];
    let mut own_cards: Vec<Option<usize>> = vec![None; workers];
    for is_noscan in [false, true] {
        let mut lab = 0;
        tails.retain(|t| {
            if t.is_noscan != is_noscan || lab == workers {
                return true;
            }
            resume[lab].push(*t);
            // After a handoff the serial copier has scanned every card.
            if !is_noscan && from_roots {
                own_cards[lab] = Some(t.block);
            }
            lab += 1;
            false
        });
    }
    card_blocks.retain(|b| !own_cards.contains(&Some(*b)));
    let large_objects = if from_roots {
        let los = heap.large_object_space.lock().unwrap();
        large_object_pieces(los.objects.values().filter(|e| !e.is_noscan))
    } else {
        Vec::new()
    };
    let (to_top, unscanned) = match &start {
        ParStart::Roots => (to_start, None),
        ParStart::Handoff {
            to_top, unscanned, ..
        } => (*to_top, Some(*unscanned)),
    };
    let reserve = Mutex::new(reserve);
    let (outcome, retired) = {
        let par = ParMinor {
            heap,
            stw,
            from_start,
            from_end,
            age_mark,
            to_start,
            to_end,
            to_top: AtomicUsize::new(to_top),
            unscanned: Mutex::new(unscanned),
            blocks: SharedPtr(blocks),
            card_blocks,
            card_next: AtomicUsize::new(0),
            large_objects,
            large_next: AtomicUsize::new(0),
            cards_scanned: AtomicUsize::new(0),
            objects: AtomicUsize::new(0),
            // SAFETY: as in `par_mark_major`.
            labs: resume
                .into_iter()
                .map(|lab_tails| {
                    // SAFETY: as in `par_mark_major`; each tail goes to one lab.
                    let mut lab = unsafe { PromotionLab::new(blocks, &reserve) };
                    lab_tails.into_iter().for_each(|t| lab.resume(t));
                    Mutex::new(lab)
                })
                .collect(),
            payloads: Deferred::new(),
        };
        // Roots, then remembered traced payloads (step 2b), on this thread;
        // after a handoff, the serial copier's promoted objects.
        let mut seed = if let ParStart::Handoff { promoted, .. } = start {
            promoted.drain(..).map(|a| a | PROMOTED_TAG).collect()
        } else {
            par.on_worker0(|w| {
                walk_all_roots(heap, roots, w);
                let mut dirty = heap
                    .dirty_traced_payloads
                    .try_lock()
                    .expect("STW GC: dirty_traced_payloads held across safepoint");
                dirty.retain(|weak| {
                    let Some(payload) = weak.upgrade() else {
                        return false;
                    };
                    // SAFETY: STW GC holds exclusive world ownership.
                    unsafe { payload.visit_roots(w) };
                    let prev = payload.gc_nursery_dirty().load(Ordering::Relaxed);
                    let next_count =
                        (prev & bex2_heap_types::TRACE_PAYLOAD_DIRTY_MASK).saturating_sub(1);
                    payload.gc_nursery_dirty().store(
                        (prev & bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT) | next_count,
                        Ordering::Relaxed,
                    );
                    next_count > 0
                });
            })
        };
        let mut first_round = true;
        let mut idle_ns = 0;
        loop {
            let grey = Grey::new(workers, std::mem::take(&mut seed));
            let cards = first_round;
            crate::par::run(workers, &|id| {
                let mut lab = par.labs[id].lock().unwrap();
                let mut w = MinorWorker::new(&par, &mut lab, Some(&grey));
                if id == 0
                    && let Some((s, e)) = par.unscanned.lock().unwrap().take()
                    && s < e
                {
                    w.ranges.push((s, e));
                }
                if cards {
                    if let Some(blk) = own_cards[id] {
                        unsafe { w.scan_block_cards(blk) };
                    }
                    loop {
                        let i = par
                            .card_next
                            .fetch_add(CARD_BLOCKS_PER_CLAIM, Ordering::Relaxed);
                        if i >= par.card_blocks.len() {
                            break;
                        }
                        for &blk in &par.card_blocks
                            [i..(i + CARD_BLOCKS_PER_CLAIM).min(par.card_blocks.len())]
                        {
                            unsafe { w.scan_block_cards(blk) };
                        }
                    }
                    loop {
                        let i = par.large_next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(start, lo, hi)) = par.large_objects.get(i) else {
                            break;
                        };
                        unsafe { w.scan_large_object_cards(start, lo, hi) };
                    }
                }
                loop {
                    if let Some(entry) = w.local.pop() {
                        unsafe { w.scan(entry) };
                    } else if !unsafe { w.scan_own() } {
                        match grey.pop_shared(&mut w.local) {
                            Some(entry) => unsafe {
                                w.scan(entry);
                            },
                            None => break,
                        }
                    }
                }
                w.finish();
                par.payloads.extend(std::mem::take(&mut w.payloads));
            });
            idle_ns += grey.idle_ns();
            first_round = false;
            let pending = par.payloads.take();
            if pending.is_empty() {
                break;
            }
            seed = par.on_worker0(|w| {
                for &entry in &pending {
                    let promote = (entry & PROMOTED_TAG != 0)
                        .then_some((heap, crate::heap::NURSERY_PROMOTION_MINOR_CYCLES));
                    unsafe { visit_rust_instance_payload(entry & !PROMOTED_TAG, w, promote) };
                }
            });
            if seed.is_empty() {
                break;
            }
        }
        let mut promoted_bytes = 0;
        let mut retired = Vec::new();
        for lab in par.labs {
            let (full, lab_tails, bytes) = lab.into_inner().unwrap().finish();
            promoted_bytes += bytes;
            retired.extend(full);
            tails.extend(lab_tails);
        }
        let outcome = ParMinorOutcome {
            to_top: par.to_top.load(Ordering::Relaxed),
            promoted_bytes,
            dirty_cards_scanned: par.cards_scanned.load(Ordering::Relaxed),
            objects: par.objects.load(Ordering::Relaxed),
            idle_ns,
        };
        (outcome, retired)
    };
    let spaces = heap.spaces_mut(stw);
    spaces.immix.lab_tails = tails;
    // Filled lab blocks with a hole left become recyclable, for the serial
    // promotion path.
    for idx in retired {
        let blk = &mut spaces.immix.blocks[idx];
        if blk.has_free_lines() {
            blk.state = BlockState::Recyclable;
            if blk.is_noscan {
                spaces.immix.noscan_pool.recyclable.push(idx);
            } else {
                spaces.immix.scan_pool.recyclable.push(idx);
            }
        } else {
            blk.state = BlockState::Full;
        }
    }
    spaces
        .immix
        .free_blocks
        .extend(reserve.into_inner().unwrap());
    spaces.immix.bytes_promoted_since_major += outcome.promoted_bytes;
    Some(outcome)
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
    let mut phases = PhaseClock::start();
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
        spaces.immix.lab_tails.clear();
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
    let old_live = {
        let spaces = unsafe { &*heap.spaces.get() };
        spaces.immix.live_bytes_after_major + spaces.immix.bytes_promoted_since_major
    };
    let workers = match phase_workers(heap, old_live >= PAR_MAJOR_MIN_OLD_BYTES) {
        n if heap.par_always() => n,
        n => sized_workers(n, old_live / PAR_MAJOR_BYTES_PER_WORKER),
    };
    phases.lap(&mut outcome, Phase::Setup);
    let par_promoted = if workers > 0 {
        par_mark_major(heap, stw, roots, from_start, from_end, workers)
    } else {
        None
    };
    let mut marker = MajorMarker {
        heap,
        stw,
        from_start,
        from_end,
        promoted_bytes: par_promoted.map_or(0, |(bytes, _)| bytes),
        mark_stack: Vec::new(),
    };
    if let Some((_, idle_ns)) = par_promoted {
        outcome.gc_threads_used = outcome.gc_threads_used.max(workers);
        outcome.gc_idle_ns += idle_ns;
        // Roots and tracing were timed together.
        phases.lap(&mut outcome, Phase::Trace);
    } else {
        walk_all_roots(heap, roots, &mut marker);
        phases.lap(&mut outcome, Phase::Roots);
        unsafe { marker.drain_mark_stack() };
        phases.lap(&mut outcome, Phase::Trace);
    }

    // 3. Revive unreachable `young_cleanup_instances` + `old_cleanup_instances`.
    {
        let mut young_cu = heap.young_cleanup_instances.lock().unwrap();
        let mut old_cu = heap.old_cleanup_instances.lock().unwrap();
        let mut surviving_old = Vec::new();
        let mut dead_cleanups: Vec<(u32, usize)> = Vec::new();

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
            if let Some(live_addr) = is_live_or_fwd(addr) {
                let live_obj = unsafe {
                    ThinPtr::<Object>::from_addr(NonNull::new_unchecked(live_addr as *mut ()))
                };
                if !unsafe { live_obj.as_ref() }
                    .flags()
                    .contains(ObjectHeaderFlags::CLEANED_UP)
                {
                    surviving_old.push(unsafe { live_obj.cast::<InstanceObject>() });
                }
            } else if !unsafe { old_ptr.cast::<Object>().as_ref() }
                .flags()
                .contains(ObjectHeaderFlags::CLEANED_UP)
            {
                let class = unsafe { *old_ptr.as_ref().class() };
                let real_class = unsafe { resolve_class_ptr(class, from_start, from_end) };
                if let Some(idx) = unsafe { real_class.as_ref().cleanup().get() } {
                    dead_cleanups.push((idx, addr));
                }
            }
        }
        *old_cu = surviving_old;
        drop(old_cu);
        drop(young_cu);

        for (cleanup_method_index, addr) in dead_cleanups {
            let live_addr = unsafe { marker.mark_or_promote(addr) };
            let inst_ptr = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(live_addr as *mut ()))
            };
            heap.finalizer_queue
                .push_stw(marker.stw, inst_ptr, cleanup_method_index);
            outcome.revived_cleanup_count += 1;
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

    phases.lap(&mut outcome, Phase::Final);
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

    phases.lap(&mut outcome, Phase::Sweep);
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
        for p in heap.old_cleanup_instances.lock().unwrap().iter_mut() {
            unsafe { fixup.fixup_word((&raw mut *p).cast::<usize>()) };
        }

        // Fixup all marked objects in non-evacuating `scan_blocks` & live non-`noscan` LOS,
        // on the marking's workers (this thread alone when it marked serially).
        // It walks the whole live heap for a few moved blocks: on a 600 MiB heap
        // (BAML in BAML's checker) 65 ms serially, 60% of the Major pause.
        // Each slot belongs to one object, so workers write disjoint slots and
        // only read the forwarding written above; Rust payloads, whose tracing
        // runs generated code, are fixed on this thread afterwards.
        let block_count = unsafe { &*heap.spaces.get() }.immix.blocks.len();
        let large_objects = {
            let los = heap.large_object_space.lock().unwrap();
            large_object_pieces(los.objects.values().filter(|e| e.marked && !e.is_noscan))
        };
        let (next_block, next_large) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let payloads = Deferred::new();
        crate::par::run(workers.max(1), &|_| {
            let fixup = DefragFixup { heap };
            let fix = |obj: usize, lo: usize, hi: usize| unsafe {
                scan_object_slots(obj, lo, hi, false, |slot| match slot {
                    SlotRef::Word(w) => fixup.fixup_word(w),
                    SlotRef::Value(v) => fixup.fixup_value(v),
                });
            };
            let mut traced = Vec::new();
            loop {
                let first = next_block.fetch_add(CARD_BLOCKS_PER_CLAIM, Ordering::Relaxed);
                if first >= block_count {
                    break;
                }
                for blk_idx in first..(first + CARD_BLOCKS_PER_CLAIM).min(block_count) {
                    let spaces = unsafe { &*heap.spaces.get() };
                    let blk = spaces.immix.block(blk_idx);
                    if blk.is_noscan
                        || matches!(blk.state, BlockState::Free | BlockState::Evacuating)
                    {
                        continue;
                    }
                    blk.for_each_marked_object(|obj| {
                        fix(obj, 0, usize::MAX);
                        if unsafe { has_traced_payload(obj) } {
                            traced.push(obj);
                        }
                    });
                }
            }
            while let Some(&(start, lo, hi)) =
                large_objects.get(next_large.fetch_add(1, Ordering::Relaxed))
            {
                fix(start, lo, hi);
                if lo == start && unsafe { has_traced_payload(start) } {
                    traced.push(start);
                }
            }
            payloads.extend(traced);
        });
        for obj in payloads.take() {
            unsafe { visit_rust_instance_payload(obj, &mut fixup, None) };
        }

        // Reset all evacuated blocks to `Free`!
        let spaces = heap.spaces_mut(stw);
        for &idx in &evac_candidates {
            spaces.immix.block_mut(idx).reset_to_free();
            spaces.immix.free_blocks.push(idx);
        }
        spaces.immix.total_defrag_blocks += defrag_blocks_evacuated as u64;
    }

    phases.lap(&mut outcome, Phase::Defrag);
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
        let res = los.sweep_unmarked(stw, &heap.va, &heap.cards, |extents| {
            release_large_extents(heap, extents, workers);
        });
        // Clean cards of all surviving LOS objects (zero Nursery pointers exist!).
        for entry in los.objects.values() {
            heap.cards
                .clean_range(stw, entry.start, entry.start + entry.mapped_len);
        }
        res
    };
    phases.lap(&mut outcome, Phase::Sweep);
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
