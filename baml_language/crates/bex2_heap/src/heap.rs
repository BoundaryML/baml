//! Shared Cheney two-space heap with lock-free `AllocationBuffer` carving and
//! unified droppable-object tracking (`StringObject`, `StringSliceObject`,
//! `BytesObject`, `RustInstanceObject`, `HostClosureObject`, plus cleanup
//! `InstanceObject`s).

use std::{
    cell::UnsafeCell,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use baml_heap2_types::{
    InstanceObject, Object, RustInstanceObject, ThinPtr, VALUE_ALIGN, checked_align_up_16,
};

use crate::space::Space;

/// Initial semi-space size (8 MiB).
pub const INITIAL_SPACE_SIZE: usize = 8 * 1024 * 1024;

/// Multiplier applied to `(live + needed)` when sizing the next semi-space.
pub const SPACE_PER_LIVE: usize = 4;

/// Minimum number of newly allocated `RustInstanceObject`s before forcing a collection.
pub const OWNED_GC_THRESHOLD: usize = 128;

/// Default off-heap external-buffer allocation threshold (32 MiB) before triggering GC.
pub const EXTERNAL_BYTES_GC_THRESHOLD: usize = 32 * 1024 * 1024;

/// Default private `AllocationBuffer` refill chunk size (64 KiB).
pub const DEFAULT_ALLOCATION_BUFFER_SIZE: usize = 64 * 1024;

/// Minimum private `AllocationBuffer` refill chunk size (16 KiB).
pub const MIN_ALLOCATION_BUFFER_SIZE: usize = 16 * 1024;

/// Maximum private `AllocationBuffer` refill chunk size (256 KiB).
pub const MAX_ALLOCATION_BUFFER_SIZE: usize = 256 * 1024;

/// Allocations larger than 16 KiB (or `> allocation_buffer_size / 4`) carve
/// directly from `heap.bump` without discarding the active `AllocationBuffer`.
pub const OVERSIZED_ALLOC_THRESHOLD: usize = 16 * 1024;

/// Computes the per-worker `AllocationBuffer` chunk size for a space of
/// `space_size` bytes shared across `num_workers` workers.
#[inline]
pub fn compute_allocation_buffer_size(space_size: usize, num_workers: usize) -> usize {
    let workers = num_workers.max(1);
    let cap = (space_size / (4 * workers)).max(MIN_ALLOCATION_BUFFER_SIZE);
    let desired = DEFAULT_ALLOCATION_BUFFER_SIZE
        .min(cap)
        .clamp(MIN_ALLOCATION_BUFFER_SIZE, MAX_ALLOCATION_BUFFER_SIZE);
    desired & !(VALUE_ALIGN - 1)
}

/// Mutable semi-space storage mutated exclusively during Stop-The-World GC.
pub struct HeapSpaces {
    pub space: Space,
    pub spare: Option<Space>,
    pub initial_space_size: usize,
    pub next_space_size: usize,
}

/// Shared two-space Cheney garbage-collected heap used concurrently by all
/// `OSWorker`s via lock-free `AllocationBuffer` carving.
pub struct Heap {
    /// Active & spare semi-spaces (mutated ONLY during Stop-The-World GC).
    pub(crate) spaces: UnsafeCell<HeapSpaces>,
    /// Cached start address of the active semi-space (for lock-free `contains()`).
    space_start: AtomicUsize,
    /// Cached exclusive end address of the active semi-space.
    space_end: AtomicUsize,
    /// Lock-free bump cursor inside `[space_start, space_end]` for carving
    /// `AllocationBuffer`s and oversized allocations.
    pub(crate) bump: AtomicUsize,
    /// All live semi-space objects whose layout owns off-heap Rust resources
    /// (`String`, `StringSlice`, `Bytes`, `RustInstance`, `HostClosure`).
    pub(crate) droppable_objects: Mutex<Vec<ThinPtr<Object>>>,
    /// Number of `RustInstanceObject`s allocated since the last GC.
    pub(crate) owned_since_gc: AtomicUsize,
    /// Number of `RustInstanceObject`s that survived the last GC.
    pub(crate) owned_live_after_gc: AtomicUsize,
    /// All live instances whose `ClassObject::hooks.cleanup.is_some()`.
    pub(crate) cleanup_instances: Mutex<Vec<ThinPtr<InstanceObject>>>,
    /// Off-heap bytes allocated via `BytesObject` / `StringObject` since last GC.
    pub(crate) external_bytes_since_gc: AtomicUsize,
    /// Off-heap bytes that survived the last GC.
    pub(crate) external_bytes_live: AtomicUsize,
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
            space_start: AtomicUsize::new(start),
            space_end: AtomicUsize::new(end),
            bump: AtomicUsize::new(start),
            droppable_objects: Mutex::new(Vec::new()),
            owned_since_gc: AtomicUsize::new(0),
            owned_live_after_gc: AtomicUsize::new(0),
            cleanup_instances: Mutex::new(Vec::new()),
            external_bytes_since_gc: AtomicUsize::new(0),
            external_bytes_live: AtomicUsize::new(0),
            collections: AtomicU64::new(0),
            stress_gc: AtomicBool::new(stress_gc),
        }
    }

    /// Creates a new shared heap with the default 8 MiB initial semi-space.
    pub fn new() -> Self {
        Self::with_initial_size(INITIAL_SPACE_SIZE)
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
    /// (used for oversized allocations without discarding the worker's `AllocationBuffer`).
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

    /// Lock-free CAS carve of a private `AllocationBuffer` range `[start, start + len)`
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

    /// Registers any droppable semi-space object (e.g. `StringSlice`, `HostClosure`)
    /// for finalizer sweeping.
    #[inline]
    pub fn register_droppable(&self, obj: ThinPtr<Object>) {
        self.droppable_objects.lock().unwrap().push(obj);
    }

    /// Registers a heap-allocated `RustInstanceObject` for finalizer sweeping
    /// and owned-object GC pressure tracking.
    #[inline]
    pub fn register_rust_instance(&self, obj: ThinPtr<RustInstanceObject>) {
        self.droppable_objects
            .lock()
            .unwrap()
            .push(unsafe { obj.cast::<Object>() });
        self.owned_since_gc.fetch_add(1, Ordering::Relaxed);
    }

    /// Registers a heap-allocated `StringObject` or `BytesObject` owning `byte_len`
    /// off-heap bytes for sweeping and external-memory GC pressure tracking.
    #[inline]
    pub fn register_external_bytes(&self, obj: ThinPtr<Object>, byte_len: usize) {
        self.droppable_objects.lock().unwrap().push(obj);
        self.external_bytes_since_gc
            .fetch_add(byte_len, Ordering::Relaxed);
    }

    /// Registers a heap-allocated `InstanceObject` whose `ClassObject::hooks.cleanup.is_some()`.
    #[inline]
    pub fn register_cleanup_instance(&self, obj: ThinPtr<InstanceObject>) {
        self.cleanup_instances.lock().unwrap().push(obj);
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
        // Entomb every remaining live droppable object before `self.spaces` is freed.
        for obj in self.droppable_objects.get_mut().unwrap().drain(..) {
            unsafe { obj.as_mut().entomb() };
        }
    }
}
