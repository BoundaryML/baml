//! Shared Cheney two-space heap with lock-free `AllocationBuffer` carving and
//! thread-safe external-backing tracking (`OwnedObject`, `BytesObject`,
//! `ExternalStringObject`, and cleanup `InstanceObject`).

use std::{
    cell::UnsafeCell,
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use bex2_heap_types::{
    object::{
        BytesObject, ExternalStringObject, FutureObject, InstanceObject, OwnedObject,
        checked_align_up_16,
    },
    value::VALUE_ALIGN,
};

use crate::space::Space;

/// Initial semi-space size (8 MiB).
pub const INITIAL_SPACE_SIZE: usize = 8 * 1024 * 1024;

/// Multiplier applied to `(live + needed)` when sizing the next semi-space.
pub const SPACE_PER_LIVE: usize = 4;

/// Minimum number of newly allocated `OwnedObject`s before forcing a collection.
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

/// Byte length threshold (`>= 4 KiB`) at which newly allocated strings use
/// non-moving `ExternalStringObject` (`Arc<[u8]>`) backing instead of inline Cheney copying.
pub const EXTERNAL_STRING_THRESHOLD: usize = 4 * 1024;

/// Reclaims a type-erased `Box<Arc<[u8]>>` backing handle stored in
/// [`BytesObject::backing`] or [`ExternalStringObject::backing`].
///
/// # Safety
/// `backing` must either be null or a pointer previously produced by
/// [`box_arc_bytes_backing`] that has not yet been dropped.
#[inline]
pub unsafe fn drop_arc_bytes_backing(backing: *const c_void) {
    if !backing.is_null() {
        unsafe {
            drop(Box::from_raw(backing.cast::<Arc<[u8]>>().cast_mut()));
        }
    }
}

/// Type-erases an `Arc<[u8]>` into a thin `*const c_void` pointer suitable for
/// [`BytesObject::backing`] and [`ExternalStringObject::backing`].
#[inline]
pub fn box_arc_bytes_backing(arc: Arc<[u8]>) -> *const c_void {
    Box::into_raw(Box::new(arc)).cast::<c_void>()
}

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

/// Wrapper making raw pointers `Send` inside `Mutex<Vec<...>>`.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct SendPtr<T>(pub *mut T);
unsafe impl<T> Send for SendPtr<T> {}
unsafe impl<T> Sync for SendPtr<T> {}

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
    /// All live `OwnedObject` pointers in the active space (swept during STW GC).
    pub(crate) owned_objects: Mutex<Vec<SendPtr<OwnedObject>>>,
    /// Settled futures an embedder watches (swept during STW GC like owned
    /// objects, see [`WatchedFuture`]).
    pub(crate) watched_futures: Mutex<Vec<WatchedFuture>>,
    /// Number of `OwnedObject`s allocated since the last GC.
    pub(crate) owned_since_gc: AtomicUsize,
    /// Number of `OwnedObject`s that survived the last GC.
    pub(crate) owned_live_after_gc: AtomicUsize,
    /// All live instances whose `ClassObject::has_cleanup != 0`.
    pub(crate) cleanup_instances: Mutex<Vec<SendPtr<InstanceObject>>>,
    /// All live `BytesObject`s with non-null off-heap `Arc<[u8]>` backing.
    pub(crate) external_bytes: Mutex<Vec<SendPtr<BytesObject>>>,
    /// All live `ExternalStringObject`s with non-null off-heap `Arc<[u8]>` backing.
    pub(crate) external_strings: Mutex<Vec<SendPtr<ExternalStringObject>>>,
    /// Off-heap bytes allocated via `BytesObject` / `ExternalStringObject` since last GC.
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
            owned_objects: Mutex::new(Vec::new()),
            watched_futures: Mutex::new(Vec::new()),
            owned_since_gc: AtomicUsize::new(0),
            owned_live_after_gc: AtomicUsize::new(0),
            cleanup_instances: Mutex::new(Vec::new()),
            external_bytes: Mutex::new(Vec::new()),
            external_strings: Mutex::new(Vec::new()),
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

    /// Returns `true` if enough `OwnedObject`s have been allocated to warrant a GC.
    #[inline]
    pub fn should_collect_for_owned(&self) -> bool {
        let live = self.owned_live_after_gc.load(Ordering::Relaxed);
        let limit = OWNED_GC_THRESHOLD.max(live.saturating_mul(2));
        self.owned_since_gc.load(Ordering::Relaxed) >= limit
    }

    /// Returns `true` if enough off-heap external `Arc<[u8]>` bytes have been allocated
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

    /// Watches a settled future: after the collection that finds it
    /// unreachable, `on_unobserved(data)` runs when nobody observed it
    /// (`FUTURE_OBSERVED_BIT` clear), otherwise `on_observed(data)`; both run
    /// after the world resumes, like owned-object destructors, and exactly one
    /// of them runs once (at teardown, `on_observed`).
    pub fn watch_future(
        &self,
        future: *mut FutureObject,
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

    /// Registers a heap-allocated `OwnedObject` for finalizer sweeping.
    #[inline]
    pub fn register_owned(&self, obj: *mut OwnedObject) {
        self.owned_objects.lock().unwrap().push(SendPtr(obj));
        self.owned_since_gc.fetch_add(1, Ordering::Relaxed);
    }

    /// Registers a heap-allocated `InstanceObject` with `ClassObject::has_cleanup != 0`.
    #[inline]
    pub fn register_cleanup_instance(&self, obj: *mut InstanceObject) {
        self.cleanup_instances.lock().unwrap().push(SendPtr(obj));
    }

    /// Registers a heap-allocated `BytesObject` with non-null `Arc<[u8]>` backing.
    #[inline]
    pub fn register_external_bytes(&self, obj: *mut BytesObject, byte_len: usize) {
        self.external_bytes.lock().unwrap().push(SendPtr(obj));
        self.external_bytes_since_gc
            .fetch_add(byte_len, Ordering::Relaxed);
    }

    /// Registers a heap-allocated `ExternalStringObject` with non-null `Arc<[u8]>` backing.
    #[inline]
    pub fn register_external_string(&self, obj: *mut ExternalStringObject, byte_len: usize) {
        self.external_strings.lock().unwrap().push(SendPtr(obj));
        self.external_bytes_since_gc
            .fetch_add(byte_len, Ordering::Relaxed);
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

/// One watched future (see [`Heap::watch_future`]).
pub(crate) struct WatchedFuture {
    pub(crate) future: *mut FutureObject,
    pub(crate) on_unobserved: unsafe extern "C" fn(*mut c_void),
    pub(crate) on_observed: unsafe extern "C" fn(*mut c_void),
    pub(crate) data: *mut c_void,
}

// SAFETY: the pointer is only read and updated by the collector during a
// stop-the-world pause; `data` belongs to the embedder's callbacks.
unsafe impl Send for WatchedFuture {}

impl Drop for Heap {
    fn drop(&mut self) {
        for w in self.watched_futures.get_mut().unwrap().drain(..) {
            // SAFETY: the embedder's callback, run once.
            unsafe { (w.on_observed)(w.data) };
        }
        // Run finalizers on any remaining owned objects when the runtime tears down.
        for SendPtr(ptr) in self.owned_objects.get_mut().unwrap().drain(..) {
            if !ptr.is_null() {
                unsafe {
                    if let Some(drop_fn) = (*ptr).drop_fn {
                        drop_fn((*ptr).data);
                    }
                }
            }
        }
        // Release all remaining external Arc<[u8]> buffers on shutdown.
        for SendPtr(ptr) in self.external_bytes.get_mut().unwrap().drain(..) {
            if !ptr.is_null() {
                unsafe { drop_arc_bytes_backing((*ptr).backing) };
            }
        }
        for SendPtr(ptr) in self.external_strings.get_mut().unwrap().drain(..) {
            if !ptr.is_null() {
                unsafe { drop_arc_bytes_backing((*ptr).backing) };
            }
        }
    }
}
