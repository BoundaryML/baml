//! GC-integrated strong and weak root table owned by [`crate::Heap`].
//!
//! `GcRootTable` is Layer 1 of the two-layer handle architecture:
//! - [`GcHandle`] is a cheap `Arc`-backed owning strong GC root. Cloning bumps
//!   the `Arc` refcount; dropping the last clone frees the table slot under a
//!   lock without allocating, touching heap memory, or waiting on STW GC.
//! - [`GcWeakHandle`] is an `Arc`-backed non-owning weak GC root whose slot is
//!   forwarded across moving collections while alive and cleared to
//!   [`Value::NULL`] once its target is collected.
//! - Heap objects are deduplicated 1:1 by current heap address (`by_addr`),
//!   with lazy post-GC rebuilds driven by a collection epoch counter.

use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};

use bex2_heap_types::Value;

use crate::{
    collector::RootVisitor,
    safepoint::{Mutator, MutatorExt},
};

/// Stable slot index into [`GcRootTable`]'s strong root storage.
///
/// Never changes when moving Stop-The-World GC relocates the underlying heap
/// object.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct RootId(pub(crate) u32);

impl RootId {
    /// Returns the raw slot index backing this root identifier.
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Stable slot index into [`GcRootTable`]'s weak root storage.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct WeakRootId(pub(crate) u32);

impl WeakRootId {
    /// Returns the raw slot index backing this weak root identifier.
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

struct GcRootInner {
    id: RootId,
    table: Weak<GcRootTable>,
}

impl Drop for GcRootInner {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade() {
            table.free_strong(self.id);
        }
    }
}

/// Owning strong GC root for a live `bex2_heap` value.
///
/// Cloning is a cheap `Arc` refcount bump. Dropping the last clone frees the
/// slot in [`GcRootTable`] (lock-only; never allocates, never touches heap
/// memory, and never waits on Stop-The-World GC).
#[derive(Clone)]
pub struct GcHandle {
    inner: Arc<GcRootInner>,
}

impl GcHandle {
    /// Returns the GC-invariant [`RootId`] for this strong root.
    #[inline]
    pub fn root_id(&self) -> RootId {
        self.inner.id
    }

    /// Returns `true` if `self` and `other` point to the exact same root
    /// allocation (`Arc::ptr_eq`).
    #[inline]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Returns the current number of live [`GcHandle`] clones sharing this root.
    #[inline]
    pub fn strong_count(&self) -> usize {
        Arc::strong_count(&self.inner)
    }
}

impl fmt::Debug for GcHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GcHandle").field(&self.inner.id).finish()
    }
}

struct GcWeakInner {
    id: WeakRootId,
    table: Weak<GcRootTable>,
}

impl Drop for GcWeakInner {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade() {
            table.free_weak(self.id);
        }
    }
}

/// Non-owning weak GC root. Does not keep its target alive across GC.
///
/// Dropping the last clone frees the weak slot (lock-only).
#[derive(Clone)]
pub struct GcWeakHandle {
    inner: Arc<GcWeakInner>,
}

impl GcWeakHandle {
    /// Returns the [`WeakRootId`] for this weak root.
    #[inline]
    pub fn weak_root_id(&self) -> WeakRootId {
        self.inner.id
    }

    /// Returns `true` if `self` and `other` point to the exact same weak root
    /// allocation (`Arc::ptr_eq`).
    #[inline]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl fmt::Debug for GcWeakHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GcWeakHandle").field(&self.inner.id).finish()
    }
}

struct RootSlot {
    value: Value,
    weak: Weak<GcRootInner>,
}

#[derive(Default)]
struct GcRootInnerTable {
    strong: Vec<Option<RootSlot>>,
    strong_free: Vec<u32>,

    weak: Vec<Option<Value>>,
    weak_free: Vec<u32>,

    /// 1:1 heap-object dedup: `(current raw heap ptr, is_panic)` -> `RootId`.
    /// Rebuilt lazily from `strong` when `by_addr_epoch != epoch` after a
    /// moving collection (skipping slots whose `weak.strong_count() == 0`).
    by_addr: HashMap<(usize, bool), RootId>,
    by_addr_epoch: u64,
    epoch: u64,
}

#[inline]
fn addr_key(val: Value) -> Option<(usize, bool)> {
    val.as_ptr()
        .map(|p| (p.addr().as_ptr() as usize, val.is_panic()))
}

impl GcRootInnerTable {
    fn rebuild_by_addr(&mut self) {
        if self.by_addr_epoch == self.epoch {
            return;
        }
        self.by_addr.clear();
        for (i, slot) in self.strong.iter().enumerate() {
            if let Some(slot) = slot
                && slot.weak.strong_count() > 0
                && let Some(addr) = addr_key(slot.value)
            {
                let id = RootId(u32::try_from(i).expect("root slot index fits u32"));
                self.by_addr.insert(addr, id);
            }
        }
        self.by_addr_epoch = self.epoch;
    }
}

/// Heap-owned strong and weak GC root table walked natively by `collector.rs`.
pub struct GcRootTable {
    inner: Mutex<GcRootInnerTable>,
    /// Fast-path atomic counters so runs with no live roots skip acquiring
    /// `inner` altogether during Stop-The-World GC pauses.
    strong_live: AtomicUsize,
    weak_live: AtomicUsize,
}

// SAFETY: All `Value` slots inside `GcRootTable` are protected by `Mutex`, only
// read/created by `RUNNING` mutators (proving no concurrent moving GC), visited
// and rewritten in place under Stop-The-World GC, and cleared without
// dereferencing heap pointers in `Drop`.
unsafe impl Send for GcRootTable {}
unsafe impl Sync for GcRootTable {}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<GcRootTable>();
    assert_send_sync::<GcHandle>();
    assert_send_sync::<GcWeakHandle>();
};

impl fmt::Debug for GcRootTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GcRootTable")
            .field("strong_live", &self.strong_count())
            .field("weak_live", &self.weak_count())
            .finish_non_exhaustive()
    }
}

impl GcRootTable {
    /// Creates an empty [`GcRootTable`] wrapped in an [`Arc`].
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(GcRootInnerTable::default()),
            strong_live: AtomicUsize::new(0),
            weak_live: AtomicUsize::new(0),
        })
    }

    #[inline]
    fn lock(&self) -> MutexGuard<'_, GcRootInnerTable> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Number of currently occupied strong root slots.
    #[inline]
    pub fn strong_count(&self) -> usize {
        self.strong_live.load(Ordering::Acquire)
    }

    /// Number of currently occupied weak root slots.
    #[inline]
    pub fn weak_count(&self) -> usize {
        self.weak_live.load(Ordering::Acquire)
    }

    /// Roots `val` and returns an owning [`GcHandle`].
    ///
    /// For heap object values, deduplicates 1:1 by current heap address so
    /// rooting the same live object twice returns handles sharing the same
    /// [`RootId`]. Non-heap immediate values are rooted in their own slot
    /// without address deduplication.
    ///
    /// Requires a `RUNNING` [`Mutator`] to prove Stop-The-World GC is not
    /// concurrently relocating `val`.
    pub fn root<E: MutatorExt>(self: &Arc<Self>, mutator: &mut Mutator<E>, val: Value) -> GcHandle {
        mutator.debug_assert_owner_thread();
        assert!(
            Arc::ptr_eq(mutator.heap().roots(), self),
            "GcRootTable::root requires a mutator from this table's heap"
        );
        debug_assert!(
            !mutator.is_in_native_or_idle(),
            "GcRootTable::root requires a RUNNING mutator"
        );
        self.root_inner(val)
    }

    /// Reads the current (possibly GC-relocated) [`Value`] for `handle`.
    ///
    /// Requires a `RUNNING` [`Mutator`]. The caller must root or consume the
    /// returned [`Value`] before the next allocation or safepoint poll.
    pub fn resolve<E: MutatorExt>(&self, mutator: &Mutator<E>, handle: &GcHandle) -> Value {
        mutator.debug_assert_owner_thread();
        assert!(
            std::ptr::eq(Arc::as_ptr(mutator.heap().roots()), self),
            "GcRootTable::resolve requires a mutator from this table's heap"
        );
        debug_assert!(
            !mutator.is_in_native_or_idle(),
            "GcRootTable::resolve requires a RUNNING mutator"
        );
        self.resolve_inner(handle)
    }

    /// Creates a non-owning [`GcWeakHandle`] targeting the value currently held
    /// by `handle`.
    ///
    /// Requires a `RUNNING` [`Mutator`] so it cannot race with Stop-The-World
    /// GC between strong scanning and weak clearing.
    pub fn downgrade<E: MutatorExt>(
        self: &Arc<Self>,
        mutator: &mut Mutator<E>,
        handle: &GcHandle,
    ) -> GcWeakHandle {
        mutator.debug_assert_owner_thread();
        assert!(
            Arc::ptr_eq(mutator.heap().roots(), self),
            "GcRootTable::downgrade requires a mutator from this table's heap"
        );
        debug_assert!(
            !mutator.is_in_native_or_idle(),
            "GcRootTable::downgrade requires a RUNNING mutator"
        );
        self.downgrade_inner(handle)
    }

    /// Attempts to upgrade `weak` back to a strong [`GcHandle`].
    ///
    /// Returns `None` if the target object was already collected (or if the
    /// weak slot held `Value::NULL`). Otherwise routes through strong-root
    /// deduplication so upgrading an object with an existing strong root
    /// returns that same [`RootId`].
    ///
    /// Requires a `RUNNING` [`Mutator`] so it cannot resurrect an
    /// unmarked/unforwarded object during Stop-The-World GC.
    pub fn upgrade<E: MutatorExt>(
        self: &Arc<Self>,
        mutator: &mut Mutator<E>,
        weak: &GcWeakHandle,
    ) -> Option<GcHandle> {
        mutator.debug_assert_owner_thread();
        assert!(
            Arc::ptr_eq(mutator.heap().roots(), self),
            "GcRootTable::upgrade requires a mutator from this table's heap"
        );
        debug_assert!(
            !mutator.is_in_native_or_idle(),
            "GcRootTable::upgrade requires a RUNNING mutator"
        );
        self.upgrade_inner(weak)
    }

    pub(crate) fn root_inner(self: &Arc<Self>, val: Value) -> GcHandle {
        let mut t = self.lock();
        self.root_locked(&mut t, val)
    }

    pub(crate) fn resolve_inner(&self, handle: &GcHandle) -> Value {
        assert!(
            std::ptr::eq(handle.inner.table.as_ptr(), self),
            "GcHandle resolved against a different GcRootTable"
        );
        let t = self.lock();
        t.strong[handle.inner.id.0 as usize]
            .as_ref()
            .expect("live GcHandle must reference an occupied strong root slot")
            .value
    }

    pub(crate) fn downgrade_inner(self: &Arc<Self>, handle: &GcHandle) -> GcWeakHandle {
        assert!(
            std::ptr::eq(handle.inner.table.as_ptr(), Arc::as_ptr(self)),
            "GcHandle downgraded against a different GcRootTable"
        );
        let mut t = self.lock();
        let val = t.strong[handle.inner.id.0 as usize]
            .as_ref()
            .expect("live GcHandle must reference an occupied strong root slot")
            .value;
        let id = if let Some(idx) = t.weak_free.pop() {
            t.weak[idx as usize] = Some(val);
            WeakRootId(idx)
        } else {
            let idx = u32::try_from(t.weak.len()).expect("weak root table capacity exceeded");
            t.weak.push(Some(val));
            // Pre-reserve so `free_weak` never allocates on host drop threads.
            if t.weak_free.capacity() < t.weak.len() {
                let additional = t.weak.len() - t.weak_free.len();
                t.weak_free.reserve(additional);
            }
            WeakRootId(idx)
        };
        self.weak_live.fetch_add(1, Ordering::Release);
        GcWeakHandle {
            inner: Arc::new(GcWeakInner {
                id,
                table: Arc::downgrade(self),
            }),
        }
    }

    pub(crate) fn upgrade_inner(self: &Arc<Self>, weak: &GcWeakHandle) -> Option<GcHandle> {
        assert!(
            std::ptr::eq(weak.inner.table.as_ptr(), Arc::as_ptr(self)),
            "GcWeakHandle upgraded against a different GcRootTable"
        );
        let mut t = self.lock();
        let val = t.weak[weak.inner.id.0 as usize]
            .expect("live GcWeakHandle must reference an occupied weak root slot");
        if val.is_null() {
            return None;
        }
        Some(self.root_locked(&mut t, val))
    }

    fn root_locked(self: &Arc<Self>, t: &mut GcRootInnerTable, val: Value) -> GcHandle {
        let addr = addr_key(val);
        if let Some(addr) = addr {
            t.rebuild_by_addr();
            if let Some(&rid) = t.by_addr.get(&addr)
                && let Some(slot) = t.strong.get(rid.0 as usize).and_then(Option::as_ref)
                && slot.value.header() == val.header()
                && let Some(inner) = slot.weak.upgrade()
            {
                return GcHandle { inner };
            }
        }

        let id = if let Some(idx) = t.strong_free.pop() {
            RootId(idx)
        } else {
            let idx = u32::try_from(t.strong.len()).expect("strong root table capacity exceeded");
            t.strong.push(None);
            // Pre-reserve so `free_strong` never allocates on host drop threads.
            if t.strong_free.capacity() < t.strong.len() {
                let additional = t.strong.len() - t.strong_free.len();
                t.strong_free.reserve(additional);
            }
            RootId(idx)
        };

        let inner = Arc::new(GcRootInner {
            id,
            table: Arc::downgrade(self),
        });
        t.strong[id.0 as usize] = Some(RootSlot {
            value: val,
            weak: Arc::downgrade(&inner),
        });
        if let Some(addr) = addr {
            // `rebuild_by_addr()` ran above whenever `addr.is_some()`, so
            // `t.by_addr_epoch == t.epoch` holds here.
            debug_assert_eq!(t.by_addr_epoch, t.epoch);
            t.by_addr.insert(addr, id);
        }
        self.strong_live.fetch_add(1, Ordering::Release);
        GcHandle { inner }
    }

    /// Frees strong slot `id`. Lock-only: never allocates, never touches heap
    /// memory, and never waits on Stop-The-World GC.
    pub(crate) fn free_strong(&self, id: RootId) {
        let mut t = self.lock();
        let idx = id.0 as usize;
        let Some(slot) = t.strong[idx].take() else {
            return;
        };
        if t.by_addr_epoch == t.epoch
            && let Some(addr) = addr_key(slot.value)
            && t.by_addr.get(&addr) == Some(&id)
        {
            t.by_addr.remove(&addr);
        }
        debug_assert!(t.strong_free.len() < t.strong_free.capacity());
        t.strong_free.push(id.0);
        self.strong_live.fetch_sub(1, Ordering::Release);
    }

    /// Frees weak slot `id`. Lock-only: never allocates, never touches heap
    /// memory, and never waits on Stop-The-World GC.
    pub(crate) fn free_weak(&self, id: WeakRootId) {
        let mut t = self.lock();
        let idx = id.0 as usize;
        if t.weak[idx].take().is_none() {
            return;
        }
        debug_assert!(t.weak_free.len() < t.weak_free.capacity());
        t.weak_free.push(id.0);
        self.weak_live.fetch_sub(1, Ordering::Release);
    }

    /// Visits every occupied strong root slot during a Stop-The-World GC pass
    /// (Minor copying, Major marking, and Immix `DefragFixup`).
    pub(crate) fn visit_roots(&self, visitor: &mut dyn RootVisitor) {
        if self.strong_live.load(Ordering::Acquire) == 0 {
            return;
        }
        // Blocking `.lock()` (NOT `.try_lock()`): host threads may run
        // lock-only `Drop` (`free_strong`) concurrently during STW pauses.
        let mut t = self.lock();
        t.epoch = t.epoch.wrapping_add(1);
        for slot in t.strong.iter_mut().flatten() {
            unsafe { visitor.visit_value(&raw mut slot.value, false) };
        }
    }

    /// Visits every occupied non-null weak root slot during a Stop-The-World GC
    /// weak pass (Minor Nursery sweep, Major mark sweep, and Immix
    /// `DefragFixup`).
    pub(crate) fn visit_weak_roots(&self, visit: &mut dyn FnMut(*mut Value)) {
        if self.weak_live.load(Ordering::Acquire) == 0 {
            return;
        }
        // Blocking `.lock()` (NOT `.try_lock()`): host threads may run
        // lock-only `Drop` (`free_weak`) concurrently during STW pauses.
        let mut t = self.lock();
        for val in t.weak.iter_mut().flatten() {
            if !val.is_null() {
                visit(&raw mut *val);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_values_root_resolve_and_free_cleanly() {
        let mut mutator = Mutator::standalone(16 * 1024);
        let table = Arc::clone(mutator.heap().roots());

        assert_eq!(table.strong_count(), 0);
        assert_eq!(table.weak_count(), 0);

        let h_int1 = table.root(&mut mutator, Value::int(42));
        let h_int2 = table.root(&mut mutator, Value::int(42));
        let h_bool = table.root(&mut mutator, Value::boolean(true));
        let h_null = table.root(&mut mutator, Value::NULL);

        // Non-heap immediates are not deduplicated via `by_addr`.
        assert_ne!(h_int1.root_id(), h_int2.root_id());
        assert_eq!(table.strong_count(), 4);

        assert_eq!(table.resolve(&mutator, &h_int1).as_int(), Some(42));
        assert_eq!(table.resolve(&mutator, &h_bool).as_boolean(), Some(true));
        assert!(table.resolve(&mutator, &h_null).is_null());

        // Downgrading `Value::NULL` produces a weak handle whose upgrade returns `None`.
        let w_null = table.downgrade(&mut mutator, &h_null);
        assert_eq!(table.weak_count(), 1);
        assert!(table.upgrade(&mut mutator, &w_null).is_none());

        drop(w_null);
        assert_eq!(table.weak_count(), 0);

        drop(h_int1);
        drop(h_int2);
        drop(h_bool);
        drop(h_null);
        assert_eq!(table.strong_count(), 0);
    }

    #[test]
    fn in_flight_drop_does_not_clobber_newer_root_id() {
        let mut mutator = Mutator::standalone(16 * 1024);
        let s = mutator.alloc_string("in-flight-drop-race-object-over-29-bytes");
        let val =
            unsafe { Value::object(bex2_heap_types::TruncatedTypeTag::from_raw(100), s.cast()) };
        let table = Arc::clone(mutator.heap().roots());

        let h1 = table.root(&mut mutator, val);
        let id1 = h1.root_id();
        assert_eq!(table.strong_count(), 1);

        // Simulate the exact race window where `Arc<GcRootInner>` refcount hits 0
        // (so `slot.weak.upgrade()` returns `None`), BEFORE `free_strong(id1)`
        // acquires `table.inner`:
        // 1. Hold `table.inner` while dropping `h1` on another thread? Even simpler:
        //    use a background thread blocked on `table.inner`, drop `h1` while main
        //    holds `table.inner` — or hold lock while spawning thread to drop `h1`
        //    and wait until `slot.weak.strong_count() == 0`, then call `root_locked`!
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let guard = table.lock();
        let handle_dropper = std::thread::spawn(move || {
            b2.wait();
            drop(h1);
        });
        barrier.wait();

        // Spin until the dropper thread has decremented `Arc<GcRootInner>` to 0
        // and is now blocked inside `free_strong(id1)` waiting for `table.inner`.
        while guard.strong[id1.0 as usize]
            .as_ref()
            .unwrap()
            .weak
            .strong_count()
            != 0
        {
            std::thread::yield_now();
        }

        // While `free_strong(id1)` is still blocked, root the exact same object!
        let mut guard = guard;
        let h2 = table.root_locked(&mut guard, val);
        let id2 = h2.root_id();
        assert_ne!(id1, id2, "dead in-flight slot must allocate a fresh RootId");
        assert_eq!(table.strong_count(), 2);

        // Release lock so `free_strong(id1)` runs now.
        drop(guard);
        handle_dropper.join().unwrap();

        // `free_strong(id1)` must have freed `id1` WITHOUT removing `id2` from `by_addr`!
        assert_eq!(table.strong_count(), 1);
        let h3 = table.root(&mut mutator, val);
        assert_eq!(
            h3.root_id(),
            id2,
            "free_strong(id1) must not clobber newer by_addr entry for id2"
        );
        assert!(h3.ptr_eq(&h2));
        assert_eq!(table.strong_count(), 1);
    }

    #[test]
    fn rebuild_by_addr_skips_in_flight_drop_slot_after_gc_epoch_bump() {
        let mut mutator = Mutator::standalone(16 * 1024);
        let s = mutator.alloc_string("rebuild-skips-in-flight-drop-over-29-bytes");
        let val =
            unsafe { Value::object(bex2_heap_types::TruncatedTypeTag::from_raw(100), s.cast()) };
        let table = Arc::clone(mutator.heap().roots());

        let h1 = table.root(&mut mutator, val);
        let id1 = h1.root_id();

        let barrier = Arc::new(std::sync::Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let mut guard = table.lock();
        let dropper = std::thread::spawn(move || {
            b2.wait();
            drop(h1);
        });
        barrier.wait();

        while guard.strong[id1.0 as usize]
            .as_ref()
            .unwrap()
            .weak
            .strong_count()
            != 0
        {
            std::thread::yield_now();
        }

        // Create live replacement `h2`, then simulate an epoch bump (as if STW GC moved objects).
        let h2 = table.root_locked(&mut guard, val);
        let id2 = h2.root_id();
        assert_ne!(id1, id2);
        guard.epoch = guard.epoch.wrapping_add(1);

        // `rebuild_by_addr` must skip `id1` (strong_count == 0) and index `id2`.
        guard.rebuild_by_addr();
        let addr = addr_key(val).unwrap();
        assert_eq!(guard.by_addr.get(&addr), Some(&id2));

        drop(guard);
        dropper.join().unwrap();
        assert_eq!(table.strong_count(), 1);
    }

    #[test]
    fn dedup_preserves_distinct_value_headers_for_same_address() {
        let mut mutator = Mutator::standalone(16 * 1024);
        let s = mutator.alloc_string("panic-flag-dedup-object-over-29-bytes");
        let plain =
            unsafe { Value::object(bex2_heap_types::TruncatedTypeTag::from_raw(100), s.cast()) };
        let panic = plain.with_panic();
        let table = Arc::clone(mutator.heap().roots());

        let h_plain1 = table.root(&mut mutator, plain);
        let h_panic1 = table.root(&mut mutator, panic);
        assert_ne!(
            h_plain1.root_id(),
            h_panic1.root_id(),
            "plain and panic values at the same address must not share a RootId"
        );
        assert!(!table.resolve(&mutator, &h_plain1).is_panic());
        assert!(table.resolve(&mutator, &h_panic1).is_panic());

        // Each header variant still deduplicates independently.
        let h_plain2 = table.root(&mut mutator, plain);
        let h_panic2 = table.root(&mut mutator, panic);
        assert_eq!(h_plain1.root_id(), h_plain2.root_id());
        assert_eq!(h_panic1.root_id(), h_panic2.root_id());
        assert_eq!(table.strong_count(), 2);
    }

    #[test]
    #[should_panic(expected = "requires a mutator from this table's heap")]
    fn root_rejects_mutator_from_different_heap() {
        let mut a = Mutator::standalone(16 * 1024);
        let b = Mutator::standalone(16 * 1024);
        let b_roots = Arc::clone(b.heap().roots());
        let _ = b_roots.root(&mut a, Value::int(1));
    }

    #[test]
    #[should_panic(expected = "requires a mutator from this table's heap")]
    fn resolve_rejects_mutator_from_different_heap() {
        let a = Mutator::standalone(16 * 1024);
        let mut b = Mutator::standalone(16 * 1024);
        let b_roots = Arc::clone(b.heap().roots());
        let h = b_roots.root(&mut b, Value::int(1));
        let _ = b_roots.resolve(&a, &h);
    }

    #[test]
    #[should_panic(expected = "requires a mutator from this table's heap")]
    fn downgrade_rejects_mutator_from_different_heap() {
        let mut a = Mutator::standalone(16 * 1024);
        let mut b = Mutator::standalone(16 * 1024);
        let b_roots = Arc::clone(b.heap().roots());
        let h = b_roots.root(&mut b, Value::int(1));
        let _ = b_roots.downgrade(&mut a, &h);
    }

    #[test]
    #[should_panic(expected = "requires a mutator from this table's heap")]
    fn upgrade_rejects_mutator_from_different_heap() {
        let mut a = Mutator::standalone(16 * 1024);
        let mut b = Mutator::standalone(16 * 1024);
        let b_roots = Arc::clone(b.heap().roots());
        let h = b_roots.root(&mut b, Value::int(1));
        let w = b_roots.downgrade(&mut b, &h);
        let _ = b_roots.upgrade(&mut a, &w);
    }
}
