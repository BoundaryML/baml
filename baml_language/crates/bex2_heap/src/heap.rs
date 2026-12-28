//! Shared STW Generational Immix (`GenImmix`) + Large Object Space (LOS) +
//! 512-byte Conditional Card Table heap with lock-free Nursery TLAB carving,
//! zero-cost proof-gated access ([`NoGc`], [`StwGuard`]),
//! first-class [`PackageArena`] registration, permanent [`Sentinels`],
//! immortal interned [`TypeObject`]s, and generational droppable-object /
//! cleanup-instance tracking.

use std::{
    cell::UnsafeCell,
    collections::{BTreeMap, VecDeque},
    ffi::c_void,
    num::NonZeroU64,
    ptr::NonNull,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use baml_type::RealizedTy;
use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, FutureObject, InstanceObject, MapEntriesObject,
    MapIndexObject, MapObject, Object, ObjectLayout, PackageArena, PackageObject,
    RustInstanceObject, SharedValue, ThinArc, ThinPtr, TraceRustPayload, TupleSlot, TypeHead,
    TypeObject, Value, atomic_store_u128_pub,
};

use crate::{
    card_table::{CARD_DIRTY, CardTable},
    immix::ImmixSpace,
    large_object_space::{LARGE_OBJECT_THRESHOLD, LargeObjectSpace},
    layout::{VALUE_ALIGN, checked_align_up_16},
    proofs::{ImmediateValue, NoGc, StwGuard},
    sentinels::Sentinels,
    space::os_page_size,
    va_arena::HeapVaLayout,
};

/// Default initial Nursery semi-space size (16 MiB for production heaps;
/// smaller `with_initial_size` values are honored for tests).
pub const INITIAL_SPACE_SIZE: usize = 16 * 1024 * 1024;

/// Legacy constant retained for API compatibility.
pub const SPACE_PER_LIVE: usize = 4;

/// Minimum number of newly allocated `RustInstanceObject`s before forcing a collection.
pub const OWNED_GC_THRESHOLD: usize = 128;

/// Default off-heap external-buffer allocation threshold (32 MiB) before triggering GC.
pub const EXTERNAL_BYTES_GC_THRESHOLD: usize = 32 * 1024 * 1024;

/// Default private TLAB refill chunk size (64 KiB).
pub const DEFAULT_TLAB_SIZE: usize = 64 * 1024;

/// Minimum private TLAB refill chunk size (16 KiB).
pub const MIN_TLAB_SIZE: usize = 16 * 1024;

/// Maximum private TLAB refill chunk size (256 KiB).
pub const MAX_TLAB_SIZE: usize = 256 * 1024;

/// Allocations strictly larger than [`LARGE_OBJECT_THRESHOLD`] (8 KiB) go directly to
/// the non-moving Large Object Space (LOS) without discarding the active TLAB.
pub const OVERSIZED_ALLOC_THRESHOLD: usize = LARGE_OBJECT_THRESHOLD;

/// Number of Nursery semi-space VA slots carved inside `[nursery_base, nursery_end)`.
/// Because STW extracts Rust ownership into `DeferredDrop` directly before releasing
/// the retired semi-space, `from_slot` is immediately reusable after every STW flip.
pub const NURSERY_SLOT_COUNT: usize = 2;

/// Number of Minor GC cycles an object allocated in the Nursery survives before
/// promotion into Old-Gen Immix under the age-mark semi-space policy (survives
/// Minor GC #1 into `to_space` below `age_mark`, promotes on Minor GC #2).
pub const NURSERY_PROMOTION_MINOR_CYCLES: u8 = 2;

/// Returns `true` if `layout` has ZERO outgoing GC pointers and should live in
/// Old-Gen `noscan_blocks` / `noscan` LOS entries.
#[inline]
pub const fn is_noscan_layout(layout: ObjectLayout) -> bool {
    matches!(
        layout,
        ObjectLayout::SmallString
            | ObjectLayout::String
            | ObjectLayout::StringSlice
            | ObjectLayout::Bytes
            | ObjectLayout::BigInt
            | ObjectLayout::MapIndex
            | ObjectLayout::Type
            | ObjectLayout::TypeAlias
    )
}

/// Returns `true` if GC-heap-allocated objects of `layout` own Rust resources
/// that must be registered in `droppables` and extracted on collection.
#[inline]
pub const fn is_droppable_layout(layout: ObjectLayout) -> bool {
    matches!(
        layout,
        ObjectLayout::String
            | ObjectLayout::StringSlice
            | ObjectLayout::Bytes
            | ObjectLayout::RustInstance
            | ObjectLayout::HostClosure
            | ObjectLayout::Type
    )
}

/// Computes the per-mutator TLAB chunk size for a Nursery of `space_size` bytes
/// shared across `num_mutators` active mutators.
#[inline]
pub fn compute_tlab_size(space_size: usize, num_mutators: usize) -> usize {
    let mutators = num_mutators.max(1);
    let cap = (space_size / (4 * mutators)).max(MIN_TLAB_SIZE);
    let desired = DEFAULT_TLAB_SIZE
        .min(cap)
        .clamp(MIN_TLAB_SIZE, MAX_TLAB_SIZE);
    desired & !(VALUE_ALIGN - 1)
}

/// Tracks one of the `NURSERY_SLOT_COUNT` virtual slots inside `va.nursery_base..va.nursery_end`.
#[derive(Clone, Copy, Debug)]
pub struct NurserySlotMeta {
    pub base: usize,
    pub committed_len: usize,
    pub pages_released: bool,
}

/// Mutable Nursery & Old-Gen Immix state mutated exclusively under [`StwGuard`].
pub struct GenSpaces {
    /// Active Nursery (`from_space`) slot index in `0..NURSERY_SLOT_COUNT`.
    pub active_slot: usize,
    /// Logical byte size of the active Nursery semi-space (`<= slot_stride`).
    pub nursery_size: usize,
    /// Minimum/initial logical Nursery size.
    pub initial_nursery_size: usize,
    /// Maximum byte stride of each Nursery VA slot.
    pub slot_stride: usize,
    /// Age-mark pointer inside the active Nursery: objects at `addr < age_mark`
    /// survived at least one Minor GC and promote to Old-Gen Immix on the next Minor GC.
    pub age_mark: usize,
    /// Per-slot virtual address & commit metadata.
    pub nursery_slots: [NurserySlotMeta; NURSERY_SLOT_COUNT],
    /// Old-Gen Immix 32 KiB block space (`scan_blocks` + `noscan_blocks`).
    pub immix: ImmixSpace,
    /// Minimum Old-Gen + LOS allocation trigger before escalating to a Major GC.
    pub min_major_trigger: usize,
    /// Current Old-Gen + LOS allocation delta threshold before triggering a Major GC.
    pub major_gc_trigger: usize,
}

impl GenSpaces {
    #[inline]
    pub fn active_nursery_start(&self) -> usize {
        self.nursery_slots[self.active_slot].base
    }

    #[inline]
    pub fn active_nursery_end(&self) -> usize {
        self.active_nursery_start() + self.nursery_size
    }

    /// Commits (and reclaims on Darwin) `[slot.base, slot.base + size)` and
    /// ensures Nursery cards are committed & pre-dirtied (`CARD_DIRTY = 0x00`)
    /// so writes into Nursery objects skip `strb` in the conditional barrier!
    pub fn ensure_nursery_slot_committed(
        &mut self,
        slot_idx: usize,
        size: usize,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) {
        let page = os_page_size();
        let need_commit = ((size + page - 1) & !(page - 1)).min(self.slot_stride);
        let slot = &mut self.nursery_slots[slot_idx];
        if need_commit > slot.committed_len {
            let add_start = slot.base + slot.committed_len;
            let add_len = need_commit - slot.committed_len;
            va.va.commit(add_start, add_len);
            cards.commit_for_heap_range(add_start, add_len, CARD_DIRTY);
            slot.committed_len = need_commit;
        }
        if slot.pages_released {
            va.va.reclaim_physical_pages(slot.base, slot.committed_len);
            slot.pages_released = false;
        }
    }
}

/// A [`PackageArena`] registered with [`Heap`] for lifetime management and
/// optional GC root scanning (`PackageObject::global_consts`).
pub struct RegisteredArena {
    /// Pointer to the arena header.
    pub arena: ThinPtr<PackageArena>,
    /// When `true`, [`Heap::drop`] releases this arena via [`PackageArena::release`].
    /// Set `false` for static `'static` arenas whose lifetime is process-wide.
    pub owned: bool,
    /// `PackageObject`s living in `arena` whose `global_consts` (`ArenaMap<LocalName, Value>`)
    /// are scanned and updated in-place as GC roots during Stop-The-World GC.
    pub packages: Vec<ThinPtr<PackageObject>>,
}

/// Immortal interned [`TypeObject`] arena owned by [`Heap`].
///
/// `TypeObject`s are immutable runtime metadata like `ClassObject`: they live at
/// fixed addresses outside the GC-managed VA arena, never move, are never collected,
/// never register in `droppables`, and are freed when [`Heap`] drops.
struct TypeInterner {
    map: BTreeMap<(Option<NonZeroU64>, RealizedTy<TypeHead>), ThinPtr<TypeObject>>,
    /// Raw pointers produced by `Box::into_raw` (stable address with zero `Unique`
    /// retagging on `Vec` growth), freed when `TypeInterner` is cleared/dropped.
    storage: Vec<*mut TypeObject>,
}

unsafe impl Send for TypeInterner {}

impl TypeInterner {
    fn new() -> Self {
        Self {
            map: BTreeMap::new(),
            storage: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.map.clear();
        for raw in self.storage.drain(..) {
            // SAFETY: every pointer in `storage` came from `Box::into_raw(Box::new(...))`
            // and `clear` is only invoked from `Heap::drop` when no mutators remain.
            unsafe { drop(Box::from_raw(raw)) };
        }
    }
}

impl Drop for TypeInterner {
    fn drop(&mut self) {
        self.clear();
    }
}

/// A queued `InstanceObject` awaiting execution of its `baml.Cleanup` hook on the
/// scheduler's single persistent `run_finalizer_queue` task. Traced directly as a GC root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingFinalizer {
    pub instance: ThinPtr<InstanceObject>,
    pub cleanup_method_index: u32,
    pub epoch: u64,
}

/// GC-traced FIFO finalizer queue owned by [`Heap`].
///
/// Step 4 of `walk_all_roots` traces every queued [`PendingFinalizer::instance`]
/// across Minor copying, Major marking/promotion, and Immix `DefragFixup`, eliminating
/// any unrooted window between GC revival and `run_finalizer_queue` execution.
pub struct FinalizerQueue {
    pub(crate) inner: Mutex<VecDeque<PendingFinalizer>>,
    enqueued_epoch: AtomicU64,
    completed_epoch: AtomicU64,
}

impl FinalizerQueue {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(VecDeque::new()),
            enqueued_epoch: AtomicU64::new(0),
            completed_epoch: AtomicU64::new(0),
        }
    }

    #[inline]
    fn push_locked(
        &self,
        guard: &mut VecDeque<PendingFinalizer>,
        instance: ThinPtr<InstanceObject>,
        cleanup_method_index: u32,
    ) -> u64 {
        let epoch = self.enqueued_epoch.load(Ordering::Relaxed) + 1;
        guard.push_back(PendingFinalizer {
            instance,
            cleanup_method_index,
            epoch,
        });
        self.enqueued_epoch.store(epoch, Ordering::SeqCst);
        epoch
    }

    /// Enqueues a newly revived cleanup instance during a Stop-The-World GC pause.
    #[inline]
    pub(crate) fn push_stw(
        &self,
        _stw: &StwGuard<'_>,
        instance: ThinPtr<InstanceObject>,
        cleanup_method_index: u32,
    ) -> u64 {
        let mut guard = self
            .inner
            .try_lock()
            .expect("STW GC: finalizer_queue.inner held across safepoint / IN_NATIVE");
        self.push_locked(&mut guard, instance, cleanup_method_index)
    }

    /// Pops the oldest pending finalizer item in FIFO order.
    #[inline]
    pub fn pop(&self) -> Option<PendingFinalizer> {
        self.inner.lock().unwrap().pop_front()
    }

    /// Returns `true` if no queued finalizer items are currently waiting to be popped.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.inner.lock().unwrap().is_empty()
    }

    /// Returns the number of queued finalizer items currently waiting to be popped.
    #[inline]
    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().len()
    }

    /// Returns the highest epoch assigned to any enqueued finalizer item (`0` if none).
    #[inline]
    pub fn enqueued_epoch(&self) -> u64 {
        self.enqueued_epoch.load(Ordering::SeqCst)
    }

    /// Returns the highest epoch whose `cleanup()` execution has completed (`0` if none).
    #[inline]
    pub fn completed_epoch(&self) -> u64 {
        self.completed_epoch.load(Ordering::SeqCst)
    }

    /// Advances `completed_epoch` to at least `epoch` and returns the resulting completed epoch.
    #[inline]
    pub fn mark_completed(&self, epoch: u64) -> u64 {
        self.completed_epoch
            .fetch_max(epoch, Ordering::SeqCst)
            .max(epoch)
    }
}

/// Shared Generational Immix (`GenImmix`) + Large Object Space (LOS) +
/// 512-byte Conditional Card Table garbage-collected heap.
pub struct Heap {
    /// Contiguous OS virtual memory arena (`[Nursery | Old Immix | LOS]`).
    pub(crate) va: HeapVaLayout,
    /// Flat 512-byte conditional card table covering `va`.
    pub(crate) cards: CardTable,
    /// STW-exclusive Nursery & Old-Gen Immix state.
    pub(crate) spaces: UnsafeCell<GenSpaces>,
    /// Non-moving Large Object Space (`> 8 KiB`), locked on rare LOS allocations.
    pub(crate) large_object_space: Mutex<LargeObjectSpace>,
    /// Bytes allocated in LOS since the last Major GC (lock-free trigger check).
    pub(crate) large_object_bytes_since_major: AtomicUsize,
    /// Cached copy of `spaces.major_gc_trigger` for lock-free LOS trigger checks.
    pub(crate) major_gc_trigger: AtomicUsize,
    /// Cached start address of the active Nursery semi-space.
    space_start: AtomicUsize,
    /// Cached exclusive end address of the active Nursery semi-space.
    space_end: AtomicUsize,
    /// Lock-free bump cursor inside `[space_start, space_end]` for carving TLABs.
    pub(crate) bump: AtomicUsize,
    /// Droppable objects residing in Nursery (swept on every Minor GC).
    pub(crate) young_droppables: Mutex<Vec<ThinPtr<Object>>>,
    /// Droppable objects residing in Old-Gen Immix (swept ONLY on Major GC!).
    pub(crate) old_droppables: Mutex<Vec<ThinPtr<Object>>>,
    /// Droppable objects residing in LOS (swept ONLY on Major GC!).
    pub(crate) large_object_droppables: Mutex<Vec<ThinPtr<Object>>>,
    /// Replaced copy-on-write `BytesObject` backing arcs deferred until the next STW pause
    /// so lock-free `as_atomic_slice()` readers cannot UAF.
    pub(crate) retired_cow_bytes: Mutex<Vec<ThinArc<[u8]>>>,
    /// Number of `RustInstanceObject`s allocated since the last GC (Minor or Major).
    pub(crate) owned_since_gc: AtomicUsize,
    /// Number of `RustInstanceObject`s promoted to Old-Gen or allocated in LOS since the last Major GC.
    pub(crate) old_owned_since_major: AtomicUsize,
    /// Number of `RustInstanceObject`s that survived the last Major GC.
    pub(crate) owned_live_after_gc: AtomicUsize,
    /// Cleanup-registered instances residing in Nursery (checked on Minor GC).
    pub(crate) young_cleanup_instances: Mutex<Vec<ThinPtr<InstanceObject>>>,
    /// Cleanup-registered instances residing in Old-Gen / LOS (checked on Major GC).
    pub(crate) old_cleanup_instances: Mutex<Vec<ThinPtr<InstanceObject>>>,
    /// GC-traced FIFO queue of revived cleanup instances awaiting `run_finalizer_queue`.
    pub(crate) finalizer_queue: FinalizerQueue,
    /// Settled failed futures watched until GC so embedders can report unobserved errors.
    pub(crate) watched_futures: Mutex<Vec<WatchedFuture>>,
    pub user_drops: crate::collector::UserDrops,
    /// Latch set on the first `register_cleanup_instance` call so programs without
    /// `baml.Cleanup` classes pay zero exit-drain overhead.
    ever_registered_cleanup: AtomicBool,
    /// Off-heap bytes allocated via `BytesObject` / `StringObject` since the last GC (Minor or Major).
    pub(crate) external_bytes_since_gc: AtomicUsize,
    /// Off-heap bytes surviving in Nursery across a Minor GC (cleared on Major GC).
    pub(crate) young_external_bytes_live: AtomicUsize,
    /// Off-heap bytes promoted to Old-Gen or allocated in LOS since the last Major GC.
    pub(crate) old_external_bytes_since_major: AtomicUsize,
    /// Off-heap bytes that survived the last Major GC.
    pub(crate) external_bytes_live: AtomicUsize,
    /// Live GC wrapper refcounts for off-heap backing-buffer pointers currently
    /// counted against `external_bytes_hard_limit` (populated only when
    /// `external_bytes_hard_limit().is_some()`, empty on native production builds).
    ///
    /// Entries are decremented and removed during STW when dead wrappers are
    /// extracted into `DeferredDrop` (strictly before `PendingEntombs` drops
    /// and frees the backing), preventing address-reuse ABA across Minor GC.
    tracked_external_backings: Mutex<std::collections::HashMap<usize, usize>>,
    #[cfg(test)]
    test_external_bytes_hard_limit: AtomicUsize,
    /// Immortal interned [`TypeObject`] arena (deduplicated, never moved or collected).
    type_interner: Mutex<TypeInterner>,
    /// Registered `PackageArena`s (for GC root tracing and teardown release).
    pub(crate) arenas: Mutex<Vec<RegisteredArena>>,
    /// Remembered set of `TraceRustPayload` instances that may hold Nursery `Value`
    /// references after their owning `RustInstanceObject` promotes to Old-Gen.
    /// Scanned during Minor GC (even on standalone workers without a scheduler)
    /// and cleared on Major GC so unreachable payloads are reclaimed without
    /// floating garbage.
    pub(crate) dirty_traced_payloads: Mutex<Vec<Weak<dyn TraceRustPayload>>>,
    /// Permanently-live singleton objects (`EMPTY_ARRAY_STORAGE`, `EMPTY_MAP_ENTRIES`, `UNKNOWN_TYPE`).
    sentinels: Sentinels,
    /// Total completed STW GC cycles (minor + major).
    collections: AtomicU64,
    /// Total completed Minor GC cycles.
    minor_collections: AtomicU64,
    /// Total completed Major GC cycles.
    major_collections: AtomicU64,
    /// When `true`, triggers a GC cycle on every allocation (from `BAML_GC_STRESS=1`).
    stress_gc: AtomicBool,
}

unsafe impl Send for Heap {}
unsafe impl Sync for Heap {}

impl Heap {
    /// Creates a new shared `GenImmix` heap with the specified initial Nursery size.
    pub fn with_initial_size(initial_size: usize) -> Self {
        let compact = initial_size < 1024 * 1024;
        let va = HeapVaLayout::new(initial_size);
        let cards = CardTable::new(va.heap_base(), va.total_len());

        let nursery_va_len = va.nursery_end - va.nursery_base;
        let slot_stride = nursery_va_len / NURSERY_SLOT_COUNT;
        let aligned_initial = checked_align_up_16(initial_size.max(VALUE_ALIGN))
            .expect("initial heap size overflow")
            .min(slot_stride);

        let mut nursery_slots = [NurserySlotMeta {
            base: 0,
            committed_len: 0,
            pages_released: false,
        }; NURSERY_SLOT_COUNT];
        for (i, slot) in nursery_slots.iter_mut().enumerate() {
            slot.base = va.nursery_base + i * slot_stride;
        }

        let immix = ImmixSpace::new(&va, compact);
        let large_object_space = LargeObjectSpace::new(&va);

        let min_major_trigger = va.min_major_trigger(compact, aligned_initial);

        let mut spaces = GenSpaces {
            active_slot: 0,
            nursery_size: aligned_initial,
            initial_nursery_size: aligned_initial,
            slot_stride,
            age_mark: nursery_slots[0].base,
            nursery_slots,
            immix,
            min_major_trigger,
            major_gc_trigger: min_major_trigger,
        };
        spaces.ensure_nursery_slot_committed(0, aligned_initial, &va, &cards);
        let start = spaces.active_nursery_start();
        let end = spaces.active_nursery_end();

        let stress_gc = crate::clock::env_flag("BAML_GC_STRESS");

        Self {
            va,
            cards,
            spaces: UnsafeCell::new(spaces),
            large_object_space: Mutex::new(large_object_space),
            large_object_bytes_since_major: AtomicUsize::new(0),
            major_gc_trigger: AtomicUsize::new(min_major_trigger),
            space_start: AtomicUsize::new(start),
            space_end: AtomicUsize::new(end),
            bump: AtomicUsize::new(start),
            young_droppables: Mutex::new(Vec::new()),
            old_droppables: Mutex::new(Vec::new()),
            large_object_droppables: Mutex::new(Vec::new()),
            retired_cow_bytes: Mutex::new(Vec::new()),
            owned_since_gc: AtomicUsize::new(0),
            old_owned_since_major: AtomicUsize::new(0),
            owned_live_after_gc: AtomicUsize::new(0),
            young_cleanup_instances: Mutex::new(Vec::new()),
            old_cleanup_instances: Mutex::new(Vec::new()),
            finalizer_queue: FinalizerQueue::new(),
            watched_futures: Mutex::new(Vec::new()),
            user_drops: crate::collector::UserDrops::default(),
            ever_registered_cleanup: AtomicBool::new(false),
            external_bytes_since_gc: AtomicUsize::new(0),
            young_external_bytes_live: AtomicUsize::new(0),
            old_external_bytes_since_major: AtomicUsize::new(0),
            external_bytes_live: AtomicUsize::new(0),
            tracked_external_backings: Mutex::new(std::collections::HashMap::new()),
            #[cfg(test)]
            test_external_bytes_hard_limit: AtomicUsize::new(0),
            type_interner: Mutex::new(TypeInterner::new()),
            arenas: Mutex::new(Vec::new()),
            dirty_traced_payloads: Mutex::new(Vec::new()),
            sentinels: Sentinels::new(),
            collections: AtomicU64::new(0),
            minor_collections: AtomicU64::new(0),
            major_collections: AtomicU64::new(0),
            stress_gc: AtomicBool::new(stress_gc),
        }
    }

    /// Creates a new shared `GenImmix` heap with the default 16 MiB Nursery.
    pub fn new() -> Self {
        Self::with_initial_size(INITIAL_SPACE_SIZE)
    }

    /// Returns the permanently-live [`Sentinels`] owned by this heap.
    #[inline]
    pub fn sentinels(&self) -> &Sentinels {
        &self.sentinels
    }

    /// Biased 512B card-table base pointer cached in `MutatorHeader::card_table_bias`.
    #[inline]
    pub fn card_table_bias(&self) -> *mut u8 {
        self.cards.bias_ptr()
    }

    /// Returns the start address of the currently active Nursery semi-space.
    #[inline]
    pub fn space_start(&self) -> usize {
        self.space_start.load(Ordering::Acquire)
    }

    /// Returns the logical byte size of the currently active Nursery semi-space.
    #[inline]
    pub fn space_size(&self) -> usize {
        let start = self.space_start.load(Ordering::Acquire);
        let end = self.space_end.load(Ordering::Acquire);
        end.saturating_sub(start)
    }

    /// Returns `(start, size)` of the spare Nursery semi-space slot.
    ///
    /// # Safety
    /// Caller must ensure no Stop-The-World GC is concurrently mutating `spaces`.
    #[inline]
    pub unsafe fn spare_info(&self) -> Option<(usize, usize)> {
        let spaces = unsafe { &*self.spaces.get() };
        let spare_idx = 1 - spaces.active_slot;
        Some((spaces.nursery_slots[spare_idx].base, spaces.nursery_size))
    }

    /// Returns `true` if `addr` lies anywhere inside this heap's managed regions
    /// (active Nursery, Old-Gen Immix, or LOS).
    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        self.va.contains(addr)
    }

    /// Returns `true` if `addr` lies inside the Nursery virtual range.
    #[inline]
    pub fn in_nursery(&self, addr: usize) -> bool {
        self.va.in_nursery(addr)
    }

    /// Returns `true` if `addr` lies inside the Old-Gen Immix virtual range.
    #[inline]
    pub fn in_old(&self, addr: usize) -> bool {
        self.va.in_old(addr)
    }

    /// Returns `true` if `addr` lies inside the Large Object Space virtual range.
    #[inline]
    pub fn in_large_object_space(&self, addr: usize) -> bool {
        self.va.in_large_object_space(addr)
    }

    /// Releases the large object starting at `addr` now instead of at the next
    /// major collection. Does nothing when no large object starts there.
    ///
    /// # Safety
    /// Nothing may refer to the object at `addr` again: no slot, root or
    /// register of any thread.
    pub unsafe fn free_large_object(&self, addr: usize) {
        if !self.in_large_object_space(addr) {
            return;
        }
        self.large_object_space
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .free_object(addr, &self.va);
    }

    /// Records that a heap string wrapper at `obj_addr` has released its
    /// off-heap backing (`backing_ptr`, `byte_len`) ahead of GC.
    ///
    /// Must be called strictly before the [`SharedStr`] is dropped so
    /// `tracked_external_backings` cannot observe a reused address.
    /// When `was_unique` is true, the off-heap buffer is about to be freed, so
    /// the young external-byte pressure counter is reduced accordingly.
    pub fn release_external_backing(
        &self,
        obj_addr: usize,
        backing_ptr: usize,
        byte_len: usize,
        was_unique: bool,
    ) {
        self.untrack_external_backing(backing_ptr);
        if !was_unique || byte_len == 0 {
            return;
        }
        let sub = |counter: &AtomicUsize, amount: usize| -> usize {
            let mut freed = 0;
            let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                freed = cur.min(amount);
                Some(cur - freed)
            });
            freed
        };
        if self.in_nursery(obj_addr) {
            let used = sub(&self.external_bytes_since_gc, byte_len);
            let rem = byte_len - used;
            if rem > 0 {
                sub(&self.young_external_bytes_live, rem);
            }
        } else if self.in_old(obj_addr) {
            let used = sub(&self.old_external_bytes_since_major, byte_len);
            let rem = byte_len - used;
            if rem > 0 {
                sub(&self.external_bytes_live, rem);
            }
        }
    }

    /// Returns total committed Old-Gen Immix bytes (for telemetry/tests).
    ///
    /// # Safety
    /// Must only be called when no STW GC is concurrently modifying Immix blocks.
    pub unsafe fn old_committed_bytes(&self) -> usize {
        let spaces = unsafe { &*self.spaces.get() };
        spaces.immix.committed_bytes()
    }

    /// Returns total live Old-Gen + LOS bytes retained after the last Major GC.
    ///
    /// # Safety
    /// Must only be called when no STW GC is concurrently modifying `spaces`.
    pub unsafe fn old_live_bytes(&self) -> usize {
        let spaces = unsafe { &*self.spaces.get() };
        let large_object_live = self
            .large_object_space
            .lock()
            .unwrap()
            .live_bytes_after_major;
        spaces.immix.live_bytes_after_major + large_object_live
    }

    /// Returns total live LOS bytes.
    pub fn large_object_live_bytes(&self) -> usize {
        self.large_object_space.lock().unwrap().total_live_bytes()
    }

    /// Returns the total number of completed Stop-The-World GC cycles (minor + major).
    #[inline]
    pub fn collections(&self) -> u64 {
        self.collections.load(Ordering::Acquire)
    }

    /// Returns the monotonically increasing GC epoch counter (incremented on every
    /// Minor and Major STW collection). Used to invalidate raw-address caches across
    /// moving GCs (e.g., `deep_copy` visited map).
    #[inline]
    pub fn gc_epoch(&self) -> u64 {
        self.collections.load(Ordering::Acquire)
    }

    /// Returns the total number of completed Minor GC cycles.
    #[inline]
    pub fn minor_collections(&self) -> u64 {
        self.minor_collections.load(Ordering::Acquire)
    }

    /// Returns the total number of completed Major GC cycles.
    #[inline]
    pub fn major_collections(&self) -> u64 {
        self.major_collections.load(Ordering::Acquire)
    }

    /// Returns whether `BAML_GC_STRESS` mode is active.
    #[inline]
    pub fn is_stress_gc(&self) -> bool {
        self.stress_gc.load(Ordering::Relaxed)
    }

    /// Enables or disables stress-GC mode (useful in deterministic unit tests).
    #[inline]
    pub fn set_stress_gc(&self, enabled: bool) {
        self.stress_gc.store(enabled, Ordering::Relaxed);
    }

    // ========================================================================
    // Zero-Cost Proof-Gated Write Barriers (Rust Runtime & Scheduler API)
    // ========================================================================

    /// Marks the 512B card containing `slot_addr` dirty (`CARD_DIRTY = 0x00`).
    #[inline]
    pub fn dirty_card(&self, slot_addr: usize) {
        self.cards.dirty_card(slot_addr);
    }

    /// Marks all 512B cards covering `[start, start + len)` dirty.
    #[inline]
    pub fn dirty_card_range(&self, start: usize, len: usize) {
        self.cards.dirty_range(start, len);
    }

    /// Marks `slot_addr`'s card dirty ONLY if `val.is_object()`.
    #[inline]
    pub fn write_barrier_value(&self, slot_addr: usize, val: Value) {
        if val.is_object() {
            self.cards.dirty_card(slot_addr);
        }
    }

    /// Proof-gated heap slot write: publishes `val` atomically into `slot` and
    /// fires the conditional 512B card mark whenever `val.is_object()`.
    #[inline]
    pub fn store_slot(&self, _no_gc: NoGc<'_>, slot: &SharedValue, val: Value) {
        unsafe { slot.store_pub_unbarriered(val) };
        if val.is_object() {
            self.cards.dirty_card(std::ptr::from_ref(slot) as usize);
        }
    }

    /// Proof-gated heap slot swap: atomically swaps `val` into `slot`,
    /// fires the conditional 512B card mark whenever `val.is_object()`,
    /// and returns the previous [`Value`].
    #[inline]
    pub fn swap_slot(&self, _no_gc: NoGc<'_>, slot: &SharedValue, val: Value) -> Value {
        let prev = unsafe { slot.swap_unbarriered(val) };
        if val.is_object() {
            self.cards.dirty_card(std::ptr::from_ref(slot) as usize);
        }
        prev
    }

    /// Proof-gated heap slot compare-exchange: atomically replaces `slot` with
    /// `new` if it currently equals `expected`, firing the conditional 512B
    /// card mark on success whenever `new.is_object()`.
    #[inline]
    pub fn compare_exchange_slot(
        &self,
        _no_gc: NoGc<'_>,
        slot: &SharedValue,
        expected: Value,
        new: Value,
    ) -> Result<Value, Value> {
        let res = unsafe { slot.compare_exchange_unbarriered(expected, new) };
        if res.is_ok() && new.is_object() {
            self.cards.dirty_card(std::ptr::from_ref(slot) as usize);
        }
        res
    }

    /// Proof-gated immediate write (`NULL`, `bool`, `int`, `float`): publishes
    /// `val` atomically with **zero** write barrier!
    #[inline]
    pub fn store_immediate(&self, _no_gc: NoGc<'_>, slot: &SharedValue, val: ImmediateValue) {
        unsafe { slot.store_pub_unbarriered(val.into_value()) };
    }

    /// Proof-gated [`TupleSlot`] write: stores `(ty, val)` into `slot` and dirties
    /// the 512B card range covering `slot` whenever `slot` does not reside in Nursery
    /// (both `ty` and `val` can hold heap pointers and a 32-byte `TupleSlot` can
    /// straddle a 512-byte card boundary).
    #[inline]
    pub fn store_tuple_slot(
        &self,
        _no_gc: NoGc<'_>,
        slot: &mut TupleSlot,
        ty: ThinPtr<TypeObject>,
        val: Value,
    ) {
        slot.ty = ty;
        slot.value = val;
        let slot_addr = std::ptr::from_ref(slot) as usize;
        if !self.in_nursery(slot_addr) {
            self.cards
                .dirty_range(slot_addr, std::mem::size_of::<TupleSlot>());
        }
    }

    /// Proof-gated atomic publication of `(len, storage)` on a locked
    /// [`ArrayObject`], dirtying `arr`'s card so Minor GC observes both new
    /// backing pointers AND shrunk lengths (for STW dead-tail clearing).
    #[inline]
    pub unsafe fn publish_array_len_and_storage(
        &self,
        _no_gc: NoGc<'_>,
        arr: *mut ArrayObject,
        len: usize,
        storage: ThinPtr<ArrayStorageObject>,
    ) {
        let addr = storage.addr().as_ptr() as u64;
        let packed = u128::from(len as u64) | (u128::from(addr) << 64);
        unsafe {
            atomic_store_u128_pub((&raw mut (*arr).len).cast::<u128>(), packed);
        }
        self.cards
            .dirty_range(arr as usize, std::mem::size_of::<ArrayObject>());
    }

    /// Proof-gated atomic publication of `(entries, index)` on a locked
    /// [`MapObject`], dirtying `map`'s card for generational tracking.
    #[inline]
    pub unsafe fn publish_map_backing(
        &self,
        _no_gc: NoGc<'_>,
        map: *mut MapObject,
        entries: ThinPtr<MapEntriesObject>,
        index: Option<ThinPtr<MapIndexObject>>,
    ) {
        let e_addr = entries.addr().as_ptr() as u64;
        let i_addr = index.map_or(0u64, |p| p.addr().as_ptr() as u64);
        let packed = u128::from(e_addr) | (u128::from(i_addr) << 64);
        unsafe {
            atomic_store_u128_pub((&raw mut (*map).entries).cast::<u128>(), packed);
        }
        self.cards
            .dirty_range(map as usize, std::mem::size_of::<MapObject>());
    }

    /// Proof-gated settlement write of `(value, trace)` on a [`FutureObject`],
    /// dirtying `future`'s card whenever either field holds a heap object pointer.
    #[inline]
    pub unsafe fn write_future_settlement(
        &self,
        _no_gc: NoGc<'_>,
        future: *mut FutureObject,
        value: Value,
        trace: Option<ThinPtr<Object>>,
    ) {
        unsafe {
            (*future).value.store_pub_unbarriered(value);
            (*future).trace = trace;
        }
        if value.is_object() || trace.is_some() {
            self.cards
                .dirty_range(future as usize, std::mem::size_of::<FutureObject>());
        }
    }

    /// Exclusive STW accessor for [`GenSpaces`], statically gated by [`StwGuard`].
    #[inline]
    pub(crate) fn spaces_mut<'a>(&'a self, _stw: &'a mut StwGuard<'_>) -> &'a mut GenSpaces {
        // SAFETY: `&mut StwGuard` proves ALL mutators are parked or pinned.
        unsafe { &mut *self.spaces.get() }
    }

    // ========================================================================
    // Allocation & Pressure Heuristics
    // ========================================================================

    #[inline]
    const fn owned_gc_threshold() -> usize {
        HeapVaLayout::owned_gc_threshold()
    }

    #[inline]
    fn external_bytes_gc_threshold(&self) -> usize {
        self.va.external_bytes_gc_threshold()
    }

    /// Number of `RustInstanceObject`s allocated since the last GC.
    #[inline]
    pub fn owned_since_gc(&self) -> usize {
        self.owned_since_gc.load(Ordering::Relaxed)
    }

    /// Number of `RustInstanceObject`s promoted to Old-Gen since the last Major GC.
    #[inline]
    pub fn old_owned_since_major(&self) -> usize {
        self.old_owned_since_major.load(Ordering::Relaxed)
    }

    /// Returns `true` if enough `RustInstanceObject`s have been allocated to warrant a GC.
    #[inline]
    pub fn should_collect_for_owned(&self) -> bool {
        let live = self.owned_live_after_gc.load(Ordering::Relaxed);
        let limit = Self::owned_gc_threshold().max(live.saturating_mul(2));
        self.owned_since_gc.load(Ordering::Relaxed) >= limit
    }

    /// Returns `true` if enough off-heap external bytes have been allocated
    /// since the last GC to warrant collecting unreachable buffers.
    #[inline]
    pub fn should_collect_for_external(&self) -> bool {
        let live = self.external_bytes_live.load(Ordering::Relaxed);
        let limit = self
            .external_bytes_gc_threshold()
            .max(live.saturating_mul(2));
        self.external_bytes_since_gc.load(Ordering::Relaxed) >= limit
    }

    /// Returns `true` if Old-Gen + LOS growth (or promoted off-heap external
    /// bytes / `RustInstanceObject`s / low Immix block headroom) since the last
    /// Major GC warrants escalating to a Major GC.
    pub(crate) fn should_run_major_after_minor(&self, stw: &StwGuard<'_>) -> bool {
        let _ = stw;
        let spaces = unsafe { &*self.spaces.get() };
        if spaces.immix.is_near_exhaustion(&self.va) {
            return true;
        }
        let large_object_since = self
            .large_object_space
            .lock()
            .unwrap()
            .bytes_allocated_since_major;
        let total_since = spaces
            .immix
            .bytes_promoted_since_major
            .saturating_add(large_object_since);
        if total_since >= spaces.major_gc_trigger {
            return true;
        }
        let ext_live = self.external_bytes_live.load(Ordering::Relaxed);
        let ext_limit = self
            .external_bytes_gc_threshold()
            .max(ext_live.saturating_mul(2));
        if self.old_external_bytes_since_major.load(Ordering::Relaxed) >= ext_limit {
            return true;
        }
        let owned_live = self.owned_live_after_gc.load(Ordering::Relaxed);
        let owned_limit = Self::owned_gc_threshold().max(owned_live.saturating_mul(2));
        self.old_owned_since_major.load(Ordering::Relaxed) >= owned_limit
    }

    /// Returns `true` if allocating `aligned_size` bytes in LOS would push
    /// `large_object_bytes_since_major` at or above `major_gc_trigger`, warranting a
    /// proactive Major GC before allocating in LOS (`NB-69`).
    #[inline]
    pub fn should_collect_major_for_large_object(&self, aligned_size: usize) -> bool {
        let page = os_page_size();
        let mapped_len = aligned_size.saturating_add(page - 1) & !(page - 1);
        let trigger = self.major_gc_trigger.load(Ordering::Acquire);
        let since = self.large_object_bytes_since_major.load(Ordering::Relaxed);
        since.saturating_add(mapped_len) >= trigger
    }

    /// Attempts to allocate a `> LARGE_OBJECT_THRESHOLD` object directly in the non-moving
    /// Large Object Space (thread-safe via `los` mutex), returning `None` on size
    /// overflow or LOS virtual address exhaustion so the caller can run a Major GC
    /// and retry (`NB-68`).
    pub fn try_alloc_large_object(&self, aligned_size: usize, is_noscan: bool) -> Option<*mut u8> {
        debug_assert!(
            aligned_size > LARGE_OBJECT_THRESHOLD && aligned_size.is_multiple_of(VALUE_ALIGN)
        );
        let page = os_page_size();
        let mapped_len = aligned_size.checked_add(page - 1)? & !(page - 1);
        let mut los = self.large_object_space.lock().unwrap();
        let ptr = los.try_alloc(aligned_size, is_noscan, &self.va, &self.cards)?;
        self.large_object_bytes_since_major
            .fetch_add(mapped_len, Ordering::Relaxed);
        Some(ptr)
    }

    /// Allocates a `> LARGE_OBJECT_THRESHOLD` object directly in the non-moving Large
    /// Object Space (thread-safe via `los` mutex).
    pub fn alloc_large_object(&self, aligned_size: usize, is_noscan: bool) -> *mut u8 {
        self.try_alloc_large_object(aligned_size, is_noscan)
            .unwrap_or_else(|| {
                crate::va_arena::heap_exhausted(
                    "large object space",
                    format_args!("requested {aligned_size} bytes"),
                )
            })
    }

    /// Interns an immutable [`TypeObject`] with an optional `canonical_id` in this
    /// heap's immortal type arena (`NB-14`).
    ///
    /// Interned [`TypeObject`]s never move, are never collected, never enter
    /// `droppables`, and are deduplicated by `(canonical_id, ty)`. Primitive types
    /// with `canonical_id == None` return the corresponding [`Sentinels`] singleton
    /// without locking.
    pub fn intern_type_with_id(
        &self,
        canonical_id: Option<NonZeroU64>,
        ty: RealizedTy<TypeHead>,
    ) -> ThinPtr<TypeObject> {
        if canonical_id.is_none() {
            match &ty {
                RealizedTy::Unknown => return self.sentinels.unknown_type,
                RealizedTy::Null => return self.sentinels.null_type,
                RealizedTy::Bool => return self.sentinels.bool_type,
                RealizedTy::Int => return self.sentinels.int_type,
                RealizedTy::Float => return self.sentinels.float_type,
                RealizedTy::String => return self.sentinels.string_type,
                RealizedTy::Uint8Array => return self.sentinels.uint8array_type,
                RealizedTy::Bigint => return self.sentinels.bigint_type,
                RealizedTy::Type => return self.sentinels.type_type,
                _ => {}
            }
        }
        let mut interner = self.type_interner.lock().unwrap();
        let key = (canonical_id, ty);
        if let Some(&existing) = interner.map.get(&key) {
            return existing;
        }
        let raw = Box::into_raw(Box::new(TypeObject::new(key.0, key.1.clone())));
        let ptr = unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
        interner.storage.push(raw);
        interner.map.insert(key, ptr);
        ptr
    }

    /// Interns an immutable [`TypeObject`] with `canonical_id = None` in this
    /// heap's immortal type arena (`NB-14`).
    #[inline]
    pub fn intern_type(&self, ty: RealizedTy<TypeHead>) -> ThinPtr<TypeObject> {
        self.intern_type_with_id(None, ty)
    }

    /// Lock-free CAS carve of an exact `aligned_size`-byte region from the
    /// active Nursery `bump` (for objects `<= LARGE_OBJECT_THRESHOLD`).
    #[inline]
    pub fn try_carve(&self, aligned_size: usize) -> Option<*mut u8> {
        debug_assert!(aligned_size >= VALUE_ALIGN && aligned_size.is_multiple_of(VALUE_ALIGN));
        let end = self.space_end.load(Ordering::Acquire);
        let mut cur = self.bump.load(Ordering::Relaxed);
        loop {
            let next = cur.checked_add(aligned_size)?;
            if next > end {
                return None;
            }
            match self
                .bump
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => return Some(cur as *mut u8),
                Err(observed) => cur = observed,
            }
        }
    }

    /// Lock-free CAS carve of a private Nursery TLAB range `[start, end)`
    /// of at least `min_bytes` and up to `desired_bytes` (aligned to 16).
    #[inline]
    pub fn try_carve_buffer(
        &self,
        min_bytes: usize,
        desired_bytes: usize,
    ) -> Option<(*mut u8, *mut u8)> {
        debug_assert!(min_bytes >= VALUE_ALIGN && min_bytes.is_multiple_of(VALUE_ALIGN));
        let end = self.space_end.load(Ordering::Acquire);
        let mut cur = self.bump.load(Ordering::Relaxed);
        loop {
            let avail = end.saturating_sub(cur);
            if avail < min_bytes {
                return None;
            }
            let carve = desired_bytes.max(min_bytes).min(avail) & !(VALUE_ALIGN - 1);
            if carve < min_bytes {
                return None;
            }
            let next = cur + carve;
            match self
                .bump
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => return Some((cur as *mut u8, next as *mut u8)),
                Err(observed) => cur = observed,
            }
        }
    }

    /// Under `--features gc_verifier`, poisons the retired Nursery semi-space
    /// immediately at the end of STW (all dead droppable resources have already
    /// been extracted into `DeferredDrop`!).
    #[cfg(feature = "gc_verifier")]
    pub(crate) fn poison_nursery_slot(&self, _stw: &StwGuard<'_>, slot_idx: usize) {
        let spaces = unsafe { &*self.spaces.get() };
        let slot = spaces.nursery_slots[slot_idx];
        let used = self
            .bump
            .load(Ordering::Relaxed)
            .saturating_sub(slot.base)
            .min(slot.committed_len);
        if used > 0 {
            unsafe {
                std::ptr::write_bytes(slot.base as *mut u8, crate::immix::POISON_BYTE, used);
            }
        }
    }

    /// Defers dropping a replaced copy-on-write [`BytesObject`](bex2_heap_types::BytesObject)
    /// backing [`ThinArc<[u8]>`] until after the next Stop-The-World GC pause so
    /// concurrent lock-free readers (`as_atomic_slice()`) cannot UAF.
    #[inline]
    pub fn retire_cow_bytes(&self, old: ThinArc<[u8]>) {
        self.record_external_bytes(old.len());
        self.retired_cow_bytes.lock().unwrap().push(old);
    }

    // ========================================================================
    // PackageArena, Droppable, & Cleanup Registration
    // ========================================================================

    pub unsafe fn register_arena(
        &self,
        arena: ThinPtr<PackageArena>,
        owned: bool,
        packages: Vec<ThinPtr<PackageObject>>,
    ) {
        let mut guard = self.arenas.lock().unwrap();
        if let Some(existing) = guard.iter_mut().find(|entry| entry.arena == arena) {
            if owned {
                existing.owned = true;
            }
            for pkg in packages {
                if !existing.packages.contains(&pkg) {
                    existing.packages.push(pkg);
                }
            }
        } else {
            guard.push(RegisteredArena {
                arena,
                owned,
                packages,
            });
        }
    }

    pub unsafe fn register_owned_arena(
        &self,
        arena: ThinPtr<PackageArena>,
        package: Option<ThinPtr<PackageObject>>,
    ) {
        unsafe { self.register_arena(arena, true, package.into_iter().collect()) };
    }

    pub unsafe fn register_static_arena(
        &self,
        arena: ThinPtr<PackageArena>,
        package: Option<ThinPtr<PackageObject>>,
    ) {
        unsafe { self.register_arena(arena, false, package.into_iter().collect()) };
    }

    pub fn arena_count(&self) -> usize {
        self.arenas.lock().unwrap().len()
    }

    /// Registers a droppable heap object in the appropriate generation list.
    #[inline]
    pub fn register_droppable(&self, obj: ThinPtr<Object>) {
        let addr = obj.addr().as_ptr() as usize;
        if self.in_large_object_space(addr) {
            self.large_object_droppables.lock().unwrap().push(obj);
        } else if self.in_old(addr) {
            self.old_droppables.lock().unwrap().push(obj);
        } else {
            self.young_droppables.lock().unwrap().push(obj);
        }
    }

    /// Flushes a batch of mutator-local droppable pointers into the shared lists.
    #[inline]
    pub(crate) fn extend_droppables(&self, iter: impl IntoIterator<Item = ThinPtr<Object>>) {
        let mut young = self.young_droppables.lock().unwrap();
        for obj in iter {
            let addr = obj.addr().as_ptr() as usize;
            if self.in_large_object_space(addr) {
                self.large_object_droppables.lock().unwrap().push(obj);
            } else if self.in_old(addr) {
                self.old_droppables.lock().unwrap().push(obj);
            } else {
                young.push(obj);
            }
        }
    }

    #[inline]
    pub(crate) fn record_rust_instance(&self) {
        self.owned_since_gc.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn record_external_bytes(&self, byte_len: usize) {
        self.external_bytes_since_gc
            .fetch_add(byte_len, Ordering::Relaxed);
    }

    /// Conservative upper bound of all live external bytes (last Major GC survivors
    /// plus young survivors, promoted bytes, and new allocations since Major GC).
    #[inline]
    pub(crate) fn estimated_external_bytes_live(&self) -> usize {
        self.external_bytes_live
            .load(Ordering::Relaxed)
            .saturating_add(self.old_external_bytes_since_major.load(Ordering::Relaxed))
            .saturating_add(self.young_external_bytes_live.load(Ordering::Relaxed))
            .saturating_add(self.external_bytes_since_gc.load(Ordering::Relaxed))
    }

    /// Hard cap on live external bytes (`Some(max_bytes)` on wasm32, `None` on
    /// native production builds; overridable in unit tests).
    #[inline]
    pub(crate) fn external_bytes_hard_limit(&self) -> Option<usize> {
        #[cfg(test)]
        {
            let override_limit = self.test_external_bytes_hard_limit.load(Ordering::Relaxed);
            if override_limit != 0 {
                return Some(override_limit);
            }
        }
        self.va.external_bytes_hard_limit()
    }

    #[cfg(test)]
    pub(crate) fn set_test_external_bytes_hard_limit(&self, max_bytes: usize) {
        self.test_external_bytes_hard_limit
            .store(max_bytes, Ordering::Relaxed);
    }

    /// Returns `true` if `backing_ptr` is currently held by at least one live
    /// GC wrapper counted against this heap's external-byte cap (always `false`
    /// on native production builds where no hard cap exists).
    #[inline]
    pub(crate) fn is_external_backing_tracked(&self, backing_ptr: usize) -> bool {
        if self.external_bytes_hard_limit().is_none() {
            return false;
        }
        self.tracked_external_backings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&backing_ptr)
    }

    /// Increments the live-wrapper refcount for `backing_ptr` and returns
    /// `true` if another live GC wrapper already held this backing (no-op
    /// returning `false` on native production builds).
    #[inline]
    pub(crate) fn track_external_backing(&self, backing_ptr: usize) -> bool {
        if self.external_bytes_hard_limit().is_none() {
            return false;
        }
        let mut map = self
            .tracked_external_backings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = map.entry(backing_ptr).or_insert(0);
        let was_tracked = *count > 0;
        *count += 1;
        was_tracked
    }

    /// Decrements the live-wrapper refcount for `backing_ptr` during STW
    /// extraction, removing the entry when it reaches `0` strictly before
    /// post-STW `Drop` can free and reuse the backing address (no-op on native
    /// production builds).
    #[inline]
    pub(crate) fn untrack_external_backing(&self, backing_ptr: usize) {
        if self.external_bytes_hard_limit().is_none() {
            return;
        }
        let mut map = self
            .tracked_external_backings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let std::collections::hash_map::Entry::Occupied(mut entry) = map.entry(backing_ptr) {
            let count = entry.get_mut();
            if *count <= 1 {
                entry.remove();
            } else {
                *count -= 1;
            }
        }
    }

    /// Replaces the tracked external-backing refcounts with the exact live
    /// wrapper counts observed during Major GC (no-op on native production builds).
    #[inline]
    pub(crate) fn replace_tracked_external_backings(
        &self,
        live: std::collections::HashMap<usize, usize>,
    ) {
        if self.external_bytes_hard_limit().is_some() {
            *self
                .tracked_external_backings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = live;
        }
    }

    #[inline]
    pub fn register_rust_instance(&self, obj: ThinPtr<RustInstanceObject>) {
        let raw = unsafe { obj.cast::<Object>() };
        let addr = raw.addr().as_ptr() as usize;
        self.register_droppable(raw);
        self.owned_since_gc.fetch_add(1, Ordering::Relaxed);
        if self.in_large_object_space(addr) || self.in_old(addr) {
            self.old_owned_since_major.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn register_external_bytes(&self, obj: ThinPtr<Object>, byte_len: usize) {
        let addr = obj.addr().as_ptr() as usize;
        self.register_droppable(obj);
        self.external_bytes_since_gc
            .fetch_add(byte_len, Ordering::Relaxed);
        if self.in_large_object_space(addr) || self.in_old(addr) {
            self.old_external_bytes_since_major
                .fetch_add(byte_len, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn register_cleanup_instance(&self, obj: ThinPtr<InstanceObject>) {
        self.ever_registered_cleanup.store(true, Ordering::Release);
        let addr = obj.addr().as_ptr() as usize;
        if self.in_nursery(addr) {
            self.young_cleanup_instances.lock().unwrap().push(obj);
        } else {
            self.old_cleanup_instances.lock().unwrap().push(obj);
        }
    }

    /// Returns the GC-traced FIFO [`FinalizerQueue`] for this heap.
    #[inline]
    /// Registers a settled [`FutureObject`] to be watched until it becomes garbage.
    ///
    /// When the future is collected without `FutureFlags::OBSERVED`, `on_unobserved(data)`
    /// runs after the world resumes; otherwise `on_observed(data)` runs (including on heap drop).
    /// Exactly one callback runs once.
    ///
    /// # Safety
    /// `data` must remain valid for the invoked callback (`on_unobserved` or `on_observed`),
    /// which may execute on any GC/teardown thread until exactly one callback fires.
    pub unsafe fn watch_future(
        &self,
        future: ThinPtr<FutureObject>,
        on_unobserved: unsafe extern "C" fn(*mut c_void),
        on_observed: unsafe extern "C" fn(*mut c_void),
        data: *mut c_void,
    ) {
        self.watched_futures.lock().unwrap().push(WatchedFuture {
            future,
            on_unobserved,
            on_observed,
            data,
        });
    }

    pub fn finalizer_queue(&self) -> &FinalizerQueue {
        &self.finalizer_queue
    }

    /// Returns `true` if any `baml.Cleanup` instance has ever been registered or
    /// queued on this heap.
    #[inline]
    pub fn has_cleanup_activity(&self) -> bool {
        self.ever_registered_cleanup.load(Ordering::Acquire)
            || self.finalizer_queue.enqueued_epoch() > 0
    }

    /// Enqueues all remaining registered non-`CLEANED_UP` instances onto
    /// [`Heap::finalizer_queue`] for final process teardown and returns the
    /// resulting `enqueued_epoch` (`0` if none were ever enqueued).
    pub fn enqueue_all_remaining_cleanups_for_shutdown(&self) -> u64 {
        let mut fq = self.finalizer_queue.inner.lock().unwrap();
        for list in [&self.young_cleanup_instances, &self.old_cleanup_instances] {
            let mut guard = list.lock().unwrap();
            for inst in guard.drain(..) {
                if unsafe { inst.cast::<Object>().as_ref() }
                    .flags()
                    .contains(bex2_heap_types::ObjectHeaderFlags::CLEANED_UP)
                {
                    continue;
                }
                if let Some(cleanup_idx) = unsafe { inst.as_ref().class().as_ref().cleanup().get() }
                {
                    self.finalizer_queue.push_locked(&mut fq, inst, cleanup_idx);
                }
            }
        }
        self.finalizer_queue.enqueued_epoch()
    }

    /// Records an Old-Gen `Arc<T>` [`TraceRustPayload`] in this heap's Minor-GC
    /// remembered set whenever `val` points into the Nursery. Nursery-only
    /// wrappers skip registration (they are traced directly in Cheney BFS and
    /// swept without resurrection if dead), and already-dirty Old-Gen payloads
    /// take a zero-write, lock-free fast path.
    #[inline]
    pub fn mark_traced_arc_dirty_if_nursery<T: TraceRustPayload>(
        &self,
        payload: &Arc<T>,
        val: Value,
    ) {
        if let Some(obj) = val.as_ptr()
            && self.in_nursery(obj.addr().as_ptr() as usize)
        {
            let dirty = payload.gc_nursery_dirty();
            let target =
                bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT | NURSERY_PROMOTION_MINOR_CYCLES;
            let prev = dirty.load(Ordering::Acquire);
            if (prev & bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT) != 0
                && prev != target
                && (dirty.swap(target, Ordering::AcqRel)
                    & bex2_heap_types::TRACE_PAYLOAD_DIRTY_MASK)
                    == 0
            {
                self.register_dirty_traced_arc(payload);
            }
        }
    }

    /// Zero-refcount fast-path variant of [`Self::mark_traced_arc_dirty_if_nursery`]
    /// for callers holding a borrowed `&T` extracted from a live `RustInstanceObject`.
    ///
    /// # Safety
    /// `payload` must point to an allocation owned by a live `Arc<T>` (created via
    /// `Arc::into_raw` / `alloc_rust_arc_traced`) that remains alive for the
    /// duration of this call.
    #[inline]
    pub unsafe fn mark_traced_payload_ref_dirty_if_nursery<T: TraceRustPayload>(
        &self,
        payload: &T,
        val: Value,
    ) {
        if let Some(obj) = val.as_ptr()
            && self.in_nursery(obj.addr().as_ptr() as usize)
        {
            let dirty = payload.gc_nursery_dirty();
            let target =
                bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT | NURSERY_PROMOTION_MINOR_CYCLES;
            let prev = dirty.load(Ordering::Acquire);
            if (prev & bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT) != 0
                && prev != target
                && (dirty.swap(target, Ordering::AcqRel)
                    & bex2_heap_types::TRACE_PAYLOAD_DIRTY_MASK)
                    == 0
            {
                // SAFETY: Caller guarantees `payload` lives inside a live `Arc<T>`.
                unsafe { self.register_dirty_traced_ref(payload) };
            }
        }
    }

    #[cold]
    fn register_dirty_traced_arc<T: TraceRustPayload>(&self, payload: &Arc<T>) {
        let weak: Weak<dyn TraceRustPayload> =
            Arc::downgrade(payload) as Weak<dyn TraceRustPayload>;
        self.dirty_traced_payloads.lock().unwrap().push(weak);
    }

    #[cold]
    unsafe fn register_dirty_traced_ref<T: TraceRustPayload>(&self, payload: &T) {
        let raw: *const T = payload;
        // SAFETY: Caller guarantees `raw` came from `Arc::<T>::into_raw` and stays live.
        let arc: Arc<T> = unsafe {
            Arc::increment_strong_count(raw);
            Arc::from_raw(raw)
        };
        self.register_dirty_traced_arc(&arc);
    }

    /// Updates cached Nursery space bounds and bump cursor during Stop-The-World GC.
    #[inline]
    pub(crate) fn publish_space_after_gc(
        &self,
        _stw: &StwGuard<'_>,
        start: usize,
        size: usize,
        bump_pos: usize,
        is_major: bool,
    ) {
        self.space_start.store(start, Ordering::Release);
        self.space_end.store(start + size, Ordering::Release);
        self.bump.store(bump_pos, Ordering::Release);
        self.collections.fetch_add(1, Ordering::Release);
        if is_major {
            self.major_collections.fetch_add(1, Ordering::Release);
        } else {
            self.minor_collections.fetch_add(1, Ordering::Release);
        }
    }
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

/// One watched settled future (see [`Heap::watch_future`]).
pub(crate) struct WatchedFuture {
    pub(crate) future: ThinPtr<FutureObject>,
    pub(crate) on_unobserved: unsafe extern "C" fn(*mut c_void),
    pub(crate) on_observed: unsafe extern "C" fn(*mut c_void),
    pub(crate) data: *mut c_void,
}

// SAFETY: `future` is only read and updated by the STW collector; `data` belongs
// to the embedder's callbacks.
unsafe impl Send for WatchedFuture {}

impl Drop for Heap {
    fn drop(&mut self) {
        for w in self.watched_futures.get_mut().unwrap().drain(..) {
            // SAFETY: embedder callback contract, runs once on teardown.
            unsafe { (w.on_observed)(w.data) };
        }
        // 1. Entomb every remaining live droppable object across all generations
        // BEFORE releasing registered arenas or unmapping VA reservations.
        for obj in self.young_droppables.get_mut().unwrap().drain(..) {
            unsafe { obj.as_mut().entomb() };
        }
        for obj in self.old_droppables.get_mut().unwrap().drain(..) {
            unsafe { obj.as_mut().entomb() };
        }
        for obj in self.large_object_droppables.get_mut().unwrap().drain(..) {
            unsafe { obj.as_mut().entomb() };
        }

        // 2. Release interned TypeObjects before releasing arenas.
        self.type_interner.get_mut().unwrap().clear();

        // 3. Release every owned `PackageArena` in reverse registration order (LIFO).
        let arenas = self.arenas.get_mut().unwrap();
        while let Some(entry) = arenas.pop() {
            if entry.owned {
                unsafe { PackageArena::release(entry.arena) };
            }
        }
        // 4. `sentinels`, `los`, `spaces`, `cards`, and `va` drop next.
    }
}
