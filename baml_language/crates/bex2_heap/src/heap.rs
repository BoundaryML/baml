//! Shared Cheney two-space heap with lock-free TLAB carving, first-class
//! [`PackageArena`] registration, permanent [`Sentinels`], and unified
//! droppable-object / cleanup-instance tracking.

use std::{
    cell::UnsafeCell,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use bex2_heap_types::{
    InstanceObject, Object, PackageArena, PackageObject, RustInstanceObject, ThinPtr,
};

use crate::{
    layout::{VALUE_ALIGN, checked_align_up_16},
    sentinels::Sentinels,
    space::{LINEAR_GROWTH_THRESHOLD, Space},
};

/// Initial semi-space size (8 MiB).
pub const INITIAL_SPACE_SIZE: usize = 8 * 1024 * 1024;

/// Multiplier applied to `(live + needed)` when sizing the next semi-space.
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

/// Allocations larger than 16 KiB (or `> tlab_size / 4`) carve directly from
/// `heap.bump` without discarding the active TLAB.
pub const OVERSIZED_ALLOC_THRESHOLD: usize = 16 * 1024;

/// Computes the per-mutator TLAB chunk size for a space of `space_size` bytes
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

/// Mutable semi-space storage mutated exclusively during Stop-The-World GC.
pub struct HeapSpaces {
    pub space: Space,
    pub spare: Option<Space>,
    pub initial_space_size: usize,
    pub next_space_size: usize,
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

/// Shared two-space Cheney garbage-collected heap used concurrently by all
/// [`crate::Mutator`]s via lock-free TLAB carving.
pub struct Heap {
    /// Active & spare semi-spaces (mutated ONLY during Stop-The-World GC).
    pub(crate) spaces: UnsafeCell<HeapSpaces>,
    /// Spare semi-space returned after post-STW `PendingEntombs` finishes entombing.
    pub(crate) recycled_spare: Mutex<Option<Space>>,
    /// Cached start address of the active semi-space (for lock-free `contains()`).
    space_start: AtomicUsize,
    /// Cached exclusive end address of the active semi-space.
    space_end: AtomicUsize,
    /// Lock-free bump cursor inside `[space_start, space_end]` for carving
    /// TLABs and oversized allocations.
    pub(crate) bump: AtomicUsize,
    /// All live semi-space objects whose layout owns off-heap Rust resources
    /// (`String`, `StringSlice`, `Bytes`, `RustInstance`, `HostClosure`, dynamic `Type`).
    pub(crate) droppable_objects: Mutex<Vec<ThinPtr<Object>>>,
    /// Number of `RustInstanceObject`s allocated since the last GC.
    pub(crate) owned_since_gc: AtomicUsize,
    /// Number of `RustInstanceObject`s that survived the last GC.
    pub(crate) owned_live_after_gc: AtomicUsize,
    /// All live instances whose `ClassObject::cleanup.is_some()`.
    pub(crate) cleanup_instances: Mutex<Vec<ThinPtr<InstanceObject>>>,
    /// Off-heap bytes allocated via `BytesObject` / `StringObject` since last GC.
    pub(crate) external_bytes_since_gc: AtomicUsize,
    /// Off-heap bytes that survived the last GC.
    pub(crate) external_bytes_live: AtomicUsize,
    /// Registered `PackageArena`s (for GC root tracing and teardown release).
    pub(crate) arenas: Mutex<Vec<RegisteredArena>>,
    /// Permanently-live singleton objects (`EMPTY_ARRAY_STORAGE`, `EMPTY_MAP_ENTRIES`, `UNKNOWN_TYPE`).
    sentinels: Sentinels,
    /// Total completed STW GC cycles.
    collections: AtomicU64,
    /// When `true`, triggers a GC cycle on every allocation (from `BAML_GC_STRESS=1`).
    stress_gc: AtomicBool,
}

unsafe impl Send for Heap {}
unsafe impl Sync for Heap {}

impl Heap {
    /// Creates a new shared heap with the specified initial semi-space size.
    pub fn with_initial_size(initial_size: usize) -> Self {
        let size =
            checked_align_up_16(initial_size.max(VALUE_ALIGN)).expect("initial heap size overflow");
        let stress_gc = std::env::var("BAML_GC_STRESS")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let space = Space::new(size);
        let start = space.start as usize;
        let end = start + space.size;
        Self {
            spaces: UnsafeCell::new(HeapSpaces {
                space,
                spare: None,
                initial_space_size: size,
                next_space_size: size,
            }),
            recycled_spare: Mutex::new(None),
            space_start: AtomicUsize::new(start),
            space_end: AtomicUsize::new(end),
            bump: AtomicUsize::new(start),
            droppable_objects: Mutex::new(Vec::new()),
            owned_since_gc: AtomicUsize::new(0),
            owned_live_after_gc: AtomicUsize::new(0),
            cleanup_instances: Mutex::new(Vec::new()),
            external_bytes_since_gc: AtomicUsize::new(0),
            external_bytes_live: AtomicUsize::new(0),
            arenas: Mutex::new(Vec::new()),
            sentinels: Sentinels::new(),
            collections: AtomicU64::new(0),
            stress_gc: AtomicBool::new(stress_gc),
        }
    }

    /// Creates a new shared heap with the default 8 MiB initial semi-space.
    pub fn new() -> Self {
        Self::with_initial_size(INITIAL_SPACE_SIZE)
    }

    /// Returns the permanently-live [`Sentinels`] owned by this heap.
    #[inline]
    pub fn sentinels(&self) -> &Sentinels {
        &self.sentinels
    }

    /// Returns the start address of the currently active semi-space.
    #[inline]
    pub fn space_start(&self) -> usize {
        self.space_start.load(Ordering::Acquire)
    }

    /// Returns the byte size of the currently active semi-space.
    #[inline]
    pub fn space_size(&self) -> usize {
        let start = self.space_start.load(Ordering::Acquire);
        let end = self.space_end.load(Ordering::Acquire);
        end.saturating_sub(start)
    }

    /// Returns the current byte size of `spare`, if a spare semi-space is cached.
    ///
    /// # Safety
    /// Caller must ensure no Stop-The-World GC is concurrently mutating `spaces`.
    #[inline]
    pub unsafe fn spare_info(&self) -> Option<(usize, usize)> {
        let spaces = unsafe { &*self.spaces.get() };
        spaces.spare.as_ref().map(|s| (s.start as usize, s.size))
    }

    /// Returns `true` if `addr` lies within the currently active semi-space.
    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        let start = self.space_start.load(Ordering::Acquire);
        let end = self.space_end.load(Ordering::Acquire);
        addr >= start && addr < end
    }

    /// Returns the number of completed Stop-The-World GC cycles.
    #[inline]
    pub fn collections(&self) -> u64 {
        self.collections.load(Ordering::Acquire)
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

    /// Returns `true` if enough `RustInstanceObject`s have been allocated to warrant a GC.
    #[inline]
    pub fn should_collect_for_owned(&self) -> bool {
        let live = self.owned_live_after_gc.load(Ordering::Relaxed);
        let limit = OWNED_GC_THRESHOLD.max(live.saturating_mul(2));
        self.owned_since_gc.load(Ordering::Relaxed) >= limit
    }

    /// Returns `true` if enough off-heap external bytes have been allocated
    /// since the last GC to warrant collecting unreachable buffers.
    #[inline]
    pub fn should_collect_for_external(&self) -> bool {
        let live = self.external_bytes_live.load(Ordering::Relaxed);
        let limit = EXTERNAL_BYTES_GC_THRESHOLD.max(live.saturating_mul(2));
        self.external_bytes_since_gc.load(Ordering::Relaxed) >= limit
    }

    /// Lock-free CAS carve of an exact `aligned_size`-byte region from `heap.bump`
    /// (used for oversized allocations without discarding the mutator's TLAB).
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

    /// Lock-free CAS carve of a private TLAB range `[start, start + len)`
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

    /// Registers a [`PackageArena`] with this heap.
    ///
    /// - If `owned` is `true`, [`Heap::drop`] will release `arena` via
    ///   [`PackageArena::release`] after entombing all semi-space objects.
    /// - Every [`PackageObject`] in `packages` has its `global_consts` map
    ///   traced (and relocated in place) as GC roots on every collection.
    ///
    /// # Safety
    /// - `arena` must point to a valid, initialized [`PackageArena`].
    /// - If `owned` is `true`, ownership transfers to `self` and the caller
    ///   must not call [`PackageArena::release`] on `arena`.
    /// - Every `PackageObject` in `packages` must live inside `arena` and
    ///   remain valid for the lifetime of `self`.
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

    /// Convenience wrapper registering a dynamic heap-owned [`PackageArena`]
    /// and optional root [`PackageObject`].
    ///
    /// # Safety
    /// As for [`Self::register_arena`] with `owned = true`.
    pub unsafe fn register_owned_arena(
        &self,
        arena: ThinPtr<PackageArena>,
        package: Option<ThinPtr<PackageObject>>,
    ) {
        unsafe { self.register_arena(arena, true, package.into_iter().collect()) };
    }

    /// Convenience wrapper registering a non-owned (e.g. `'static`) [`PackageArena`]
    /// and optional root [`PackageObject`].
    ///
    /// # Safety
    /// As for [`Self::register_arena`] with `owned = false`.
    pub unsafe fn register_static_arena(
        &self,
        arena: ThinPtr<PackageArena>,
        package: Option<ThinPtr<PackageObject>>,
    ) {
        unsafe { self.register_arena(arena, false, package.into_iter().collect()) };
    }

    /// Returns the number of registered [`PackageArena`]s.
    pub fn arena_count(&self) -> usize {
        self.arenas.lock().unwrap().len()
    }

    /// Registers any droppable semi-space object (e.g. `StringSlice`, `HostClosure`,
    /// dynamic `Type`) for post-STW `entomb()` sweeping.
    #[inline]
    pub fn register_droppable(&self, obj: ThinPtr<Object>) {
        self.droppable_objects.lock().unwrap().push(obj);
    }

    /// Flushes a batch of mutator-local droppable pointers into the shared heap list.
    #[inline]
    pub(crate) fn extend_droppables(&self, iter: impl IntoIterator<Item = ThinPtr<Object>>) {
        self.droppable_objects.lock().unwrap().extend(iter);
    }

    /// Records `RustInstanceObject` allocation pressure without touching the shared
    /// droppable mutex (object pointer is tracked in the mutator's local buffer).
    #[inline]
    pub(crate) fn record_rust_instance(&self) {
        self.owned_since_gc.fetch_add(1, Ordering::Relaxed);
    }

    /// Records off-heap external byte pressure without touching the shared
    /// droppable mutex (object pointer is tracked in the mutator's local buffer).
    #[inline]
    pub(crate) fn record_external_bytes(&self, byte_len: usize) {
        self.external_bytes_since_gc
            .fetch_add(byte_len, Ordering::Relaxed);
    }

    /// Registers a heap-allocated `RustInstanceObject` for post-STW `entomb()`
    /// sweeping and owned-object GC pressure tracking.
    #[inline]
    pub fn register_rust_instance(&self, obj: ThinPtr<RustInstanceObject>) {
        self.droppable_objects
            .lock()
            .unwrap()
            .push(unsafe { obj.cast::<Object>() });
        self.owned_since_gc.fetch_add(1, Ordering::Relaxed);
    }

    /// Registers a heap-allocated `StringObject` or `BytesObject` owning `byte_len`
    /// off-heap bytes for post-STW `entomb()` sweeping and external-memory GC
    /// pressure tracking.
    #[inline]
    pub fn register_external_bytes(&self, obj: ThinPtr<Object>, byte_len: usize) {
        self.droppable_objects.lock().unwrap().push(obj);
        self.external_bytes_since_gc
            .fetch_add(byte_len, Ordering::Relaxed);
    }

    /// Registers a heap-allocated `InstanceObject` whose `ClassObject::cleanup.is_some()`.
    #[inline]
    pub fn register_cleanup_instance(&self, obj: ThinPtr<InstanceObject>) {
        self.cleanup_instances.lock().unwrap().push(obj);
    }

    /// Drains all remaining registered cleanup instances (used during final
    /// teardown while a mutator is still live to run BAML cleanup hooks).
    pub fn drain_cleanup_instances(&self) -> Vec<crate::collector::CleanupInstance> {
        let mut guard = self.cleanup_instances.lock().unwrap();
        guard
            .drain(..)
            .filter_map(|inst| {
                let cleanup_idx = unsafe { *inst.as_ref().class().as_ref().cleanup() }?;
                Some(crate::collector::CleanupInstance {
                    instance: inst,
                    cleanup_method_index: cleanup_idx,
                })
            })
            .collect()
    }

    /// Returns a retired semi-space back to the spare cache after post-STW
    /// entombing finishes, advising the OS to drop physical pages if large
    /// (or immediately unmapping it if smaller than the active semi-space).
    pub(crate) fn recycle_space(&self, space: Space) {
        let active_size = self.space_size();
        if space.size < active_size {
            // Too small to ever be reused as the next to-space; drop (`munmap`) now.
            drop(space);
            return;
        }
        if space.size > LINEAR_GROWTH_THRESHOLD {
            space.release_physical_pages();
        }
        let mut guard = self.recycled_spare.lock().unwrap();
        let replace = guard.as_ref().is_none_or(|cur| space.size >= cur.size);
        if replace {
            *guard = Some(space);
        }
    }

    /// Updates cached space bounds and bump cursor during Stop-The-World GC.
    ///
    /// # Safety
    /// Must only be called while the world is stopped.
    #[inline]
    pub(crate) unsafe fn publish_space_after_gc(&self, start: usize, size: usize, bump_pos: usize) {
        self.space_start.store(start, Ordering::Release);
        self.space_end.store(start + size, Ordering::Release);
        self.bump.store(bump_pos, Ordering::Release);
        self.collections.fetch_add(1, Ordering::Release);
    }
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        // 1. Entomb every remaining live droppable semi-space object BEFORE
        // releasing any registered arenas or freeing `self.spaces`.
        for obj in self.droppable_objects.get_mut().unwrap().drain(..) {
            unsafe { obj.as_mut().entomb() };
        }

        // 2. Release every owned `PackageArena` in reverse registration order (LIFO).
        let arenas = self.arenas.get_mut().unwrap();
        while let Some(entry) = arenas.pop() {
            if entry.owned {
                unsafe { PackageArena::release(entry.arena) };
            }
        }
        // 3. `self.sentinels`, `self.recycled_spare`, and `self.spaces` drop next.
    }
}
