//! Layer 2 FFI Handle Table (`bex2_boundary::HandleTable`): 100% safe Rust,
//! zero GC plumbing, zero nested locks.
//!
//! GC rooting, moving-GC fixup, weak-slot clearing, and heap-object address
//! deduplication live in Layer 1 (`bex2_heap::GcRootTable`), exposed via
//! `Arc`-backed [`GcHandle`] and [`GcWeakHandle`] tokens.
//!
//! This module is a pure FFI key table mapping opaque `u64` wire keys to
//! `GcHandle` / `GcWeakHandle` tokens:
//!
//! ```text
//!  63        62             40 39                                     0
//! ┌─────────┬─────────────────┬────────────────────────────────────────┐
//! │ weak(1) │ library_tag(23) │        monotonic_seq (40 bits)         │
//! └─────────┴─────────────────┴────────────────────────────────────────┘
//! ```
//!
//! - `weak(1)` (`WEAK_BIT = 1 << 63`): separates strong (`0`) and weak (`1`)
//!   wire keys in O(1) before taking any lock.
//! - `library_tag(23)`: FNV-1a mix of a static address in this loaded shared
//!   library + init `GENERATION` counter, rejecting cross-library and
//!   pre-shutdown keys in O(1).
//! - `monotonic_seq(40)`: starts at `1` (~1.1 trillion handles per library
//!   init), eliminating ABA slot reuse.
//!
//! Locking discipline (ZERO nested locks):
//! `FfiInner`'s mutex is NEVER held while dropping a [`GcHandle`] /
//! [`GcWeakHandle`] or calling any `bex2_heap::GcRootTable` method (`root`,
//! `resolve_root`, `downgrade_root`, `upgrade_root`). Every operation clones or
//! removes the handle under `FfiInner`'s lock, drops the `MutexGuard`, and only
//! THEN drops or resolves the GC handle.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use bex2_abi::OSWorker;
use bex2_heap::{GcHandle, GcWeakHandle, RootId};
use bex2_heap_types::Value;

const SEQ_BITS: u32 = 40;
const TAG_BITS: u32 = 23;
const WEAK_BIT: u64 = 1u64 << 63;
const TAG_MASK: u64 = (1u64 << TAG_BITS) - 1;
const SEQ_MASK: u64 = (1u64 << SEQ_BITS) - 1;

/// Result of attempting to upgrade a weak handle on a live worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpgradeResult {
    /// The weak handle id is unknown, invalid, or already released.
    Unknown,
    /// The weak handle is valid, but its target object was already collected by GC.
    Collected,
    /// The target object is still alive; upgraded to strong handle id (retaining
    /// any existing strong handle via `RootId` to preserve 1:1 identity).
    Live(u64),
}

/// Resolved [`GcHandle`]s captured when an async call/reply byte frame is
/// accepted.
///
/// Cloning a [`GcHandle`] bumps its `Arc` refcount, so if the host immediately
/// calls `baml_lib_release(id)` after submitting the call/reply:
/// - `FfiInner.strong` immediately forgets `id` (rejecting any new call naming `id`),
/// - while `CapturedHandles` keeps the GC root alive until the worker decodes
///   the accepted frame and drops `CapturedHandles`.
#[derive(Clone, Default, Debug)]
pub struct CapturedHandles {
    by_id: HashMap<u64, Option<GcHandle>>,
}

impl CapturedHandles {
    /// Constructs a [`CapturedHandles`] containing a single already-resolved handle.
    pub fn from_single(id: u64, handle: GcHandle) -> Self {
        let mut by_id = HashMap::with_capacity(1);
        by_id.insert(id, Some(handle));
        Self { by_id }
    }

    /// Returns the captured [`GcHandle`] for wire key `id`, or `None` if `id`
    /// was absent, invalid, or already released at capture time.
    #[inline]
    pub fn get(&self, id: u64) -> Option<&GcHandle> {
        self.by_id.get(&id).and_then(Option::as_ref)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

struct StrongRow {
    handle: GcHandle,
    count: u32,
}

struct FfiInner {
    next_seq: u64,
    strong: HashMap<u64, StrongRow>,
    /// 1:1 wire key per GC-invariant [`RootId`].
    by_root: HashMap<RootId, u64>,
    weak: HashMap<u64, GcWeakHandle>,
}

impl Default for FfiInner {
    fn default() -> Self {
        Self {
            next_seq: 1,
            strong: HashMap::new(),
            by_root: HashMap::new(),
            weak: HashMap::new(),
        }
    }
}

impl FfiInner {
    fn alloc_seq(&mut self) -> Result<u64, String> {
        if self.next_seq > SEQ_MASK {
            return Err("handle sequence space exhausted (2^40 - 1)".to_string());
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        Ok(seq)
    }
}

/// Layer 2 FFI handle table mapping opaque `u64` wire keys to Layer 1
/// [`GcHandle`] / [`GcWeakHandle`] tokens.
pub struct HandleTable {
    inner: Mutex<FfiInner>,
    /// 23-bit library/init fingerprint baked into every strong and weak key.
    tag: u64,
}

impl Default for HandleTable {
    fn default() -> Self {
        Self::new(0)
    }
}

impl HandleTable {
    /// Creates a handle table for the library started as init number `library_tag`.
    pub fn new(library_tag: u16) -> Self {
        static HERE: u8 = 0;
        // FNV-1a over the address of a static in this copy of the shared library.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in (std::ptr::from_ref(&HERE) as usize).to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let tag = ((h >> 40) ^ h).wrapping_add(u64::from(library_tag)) & TAG_MASK;
        Self {
            inner: Mutex::new(FfiInner::default()),
            tag,
        }
    }

    #[inline]
    fn lock(&self) -> MutexGuard<'_, FfiInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[inline]
    fn strong_key(&self, seq: u64) -> u64 {
        (self.tag << SEQ_BITS) | seq
    }

    #[inline]
    fn weak_key(&self, seq: u64) -> u64 {
        WEAK_BIT | self.strong_key(seq)
    }

    #[inline]
    fn is_strong_key(&self, id: u64) -> bool {
        (id & WEAK_BIT) == 0 && ((id >> SEQ_BITS) & TAG_MASK) == self.tag && (id & SEQ_MASK) != 0
    }

    #[inline]
    fn is_weak_key(&self, id: u64) -> bool {
        (id & WEAK_BIT) != 0 && ((id >> SEQ_BITS) & TAG_MASK) == self.tag && (id & SEQ_MASK) != 0
    }

    /// Issues (or bumps the host refcount of) a strong wire key for `handle`.
    ///
    /// Deduplicates 1:1 by `handle.root_id()` (which is GC-invariant). Any
    /// duplicate `GcHandle` is dropped strictly outside `FfiInner`'s lock.
    pub fn issue(&self, handle: GcHandle) -> Result<u64, String> {
        let rid = handle.root_id();
        let (res, extra_handle) = {
            let mut t = self.lock();
            if let Some(&existing_id) = t.by_root.get(&rid) {
                let row = t
                    .strong
                    .get_mut(&existing_id)
                    .expect("by_root must reference a live strong row");
                if row.count == u32::MAX {
                    (
                        Err("a handle was sent 2^32 - 1 times without a release".to_string()),
                        Some(handle),
                    )
                } else {
                    row.count += 1;
                    (Ok(existing_id), Some(handle))
                }
            } else {
                match t.alloc_seq() {
                    Ok(seq) => {
                        let key = self.strong_key(seq);
                        t.by_root.insert(rid, key);
                        t.strong.insert(key, StrongRow { handle, count: 1 });
                        (Ok(key), None)
                    }
                    Err(e) => (Err(e), Some(handle)),
                }
            }
        };
        // Lock released before dropping any duplicate `GcHandle`.
        drop(extra_handle);
        res
    }

    /// Roots `value` in `worker`'s `GcRootTable` and issues a strong wire key.
    /// Zero nested locks: Layer 1 `root()` completes before Layer 2 `issue()`.
    pub fn issue_value(&self, worker: &mut OSWorker, value: Value) -> Result<u64, String> {
        let gc_handle = worker.root(value);
        self.issue(gc_handle)
    }

    /// Resolves strong wire key `id` to a cloned [`GcHandle`] (lock-only).
    pub fn resolve(&self, id: u64) -> Option<GcHandle> {
        if !self.is_strong_key(id) {
            return None;
        }
        let t = self.lock();
        t.strong.get(&id).map(|row| row.handle.clone())
    }

    /// Resolves strong wire key `id` to its current (possibly GC-relocated)
    /// [`Value`] on `worker`. Zero nested locks.
    pub fn resolve_value(&self, worker: &OSWorker, id: u64) -> Option<Value> {
        let gc_handle = self.resolve(id)?;
        let val = worker.resolve_root(&gc_handle);
        drop(gc_handle);
        Some(val)
    }

    /// Captures all unique wire keys in `ids` under a single `FfiInner` lock so
    /// an accepted async call/reply frame stays valid even if the host releases
    /// those keys immediately after submission.
    pub fn capture(&self, ids: &[u64]) -> CapturedHandles {
        if ids.is_empty() {
            return CapturedHandles::default();
        }
        let t = self.lock();
        let mut by_id = HashMap::with_capacity(ids.len());
        for &id in ids {
            by_id.entry(id).or_insert_with(|| {
                if !self.is_strong_key(id) {
                    return None;
                }
                t.strong.get(&id).map(|row| row.handle.clone())
            });
        }
        drop(t);
        CapturedHandles { by_id }
    }

    /// Increments the host refcount of live strong handle `id` by 1.
    /// Returns `Ok(false)` for an unknown, stale, or weak handle; `Err` on overflow.
    pub fn retain(&self, id: u64) -> Result<bool, String> {
        if !self.is_strong_key(id) {
            return Ok(false);
        }
        let mut t = self.lock();
        let Some(row) = t.strong.get_mut(&id) else {
            return Ok(false);
        };
        if row.count == u32::MAX {
            return Err("handle retain count overflow (2^32 - 1)".to_string());
        }
        row.count += 1;
        Ok(true)
    }

    /// Releases one host count of strong handle `id`. Lock-only (never touches
    /// heap memory or waits on STW GC). When the count hits 0, removes `id`
    /// from `strong` / `by_root`, releases `FfiInner`'s lock, and THEN drops
    /// the [`GcHandle`].
    pub fn release(&self, id: u64) -> bool {
        if !self.is_strong_key(id) {
            return false;
        }
        let (found, popped) = {
            let mut t = self.lock();
            let Some(row) = t.strong.get_mut(&id) else {
                return false;
            };
            row.count -= 1;
            if row.count > 0 {
                (true, None)
            } else {
                let row = t.strong.remove(&id).expect("checked above");
                let rid = row.handle.root_id();
                if t.by_root.get(&rid) == Some(&id) {
                    t.by_root.remove(&rid);
                }
                (true, Some(row.handle))
            }
        };
        // Drop `GcHandle` strictly after releasing `FfiInner`'s lock.
        drop(popped);
        found
    }

    /// Returns whether strong wire key `id` is currently live for the host.
    pub fn contains(&self, id: u64) -> bool {
        if !self.is_strong_key(id) {
            return false;
        }
        self.lock().strong.contains_key(&id)
    }

    /// Checks whether two live strong handles refer to the same underlying
    /// heap object. Returns `None` if either handle is unknown, stale, or weak.
    pub fn same(&self, a: u64, b: u64) -> Option<bool> {
        if !self.is_strong_key(a) || !self.is_strong_key(b) {
            return None;
        }
        let t = self.lock();
        if !t.strong.contains_key(&a) || !t.strong.contains_key(&b) {
            return None;
        }
        // `by_root` enforces 1:1 strong wire key per `RootId`.
        Some(a == b)
    }

    /// Inserts a Layer 1 [`GcWeakHandle`] and returns a fresh weak wire key.
    pub fn insert_weak(&self, weak: GcWeakHandle) -> Result<u64, String> {
        let (res, rejected) = {
            let mut t = self.lock();
            match t.alloc_seq() {
                Ok(seq) => {
                    let key = self.weak_key(seq);
                    t.weak.insert(key, weak);
                    (Ok(key), None)
                }
                Err(e) => (Err(e), Some(weak)),
            }
        };
        drop(rejected);
        res
    }

    /// Resolves weak wire key `id` to a cloned [`GcWeakHandle`] (lock-only).
    pub fn resolve_weak(&self, id: u64) -> Option<GcWeakHandle> {
        if !self.is_weak_key(id) {
            return None;
        }
        let t = self.lock();
        t.weak.get(&id).cloned()
    }

    /// Releases weak wire key `id`. Lock-only; drops [`GcWeakHandle`] strictly
    /// after releasing `FfiInner`'s lock.
    pub fn weak_release(&self, id: u64) -> bool {
        if !self.is_weak_key(id) {
            return false;
        }
        let popped = {
            let mut t = self.lock();
            t.weak.remove(&id)
        };
        let found = popped.is_some();
        drop(popped);
        found
    }

    /// Downgrades live strong handle `strong_id` into a weak wire key on a
    /// `RUNNING` mutator (`H2`). Zero nested locks.
    pub fn downgrade_on_worker(
        &self,
        worker: &mut OSWorker,
        strong_id: u64,
    ) -> Result<Option<u64>, String> {
        let Some(gc_handle) = self.resolve(strong_id) else {
            return Ok(None);
        };
        let gc_weak = worker.downgrade_root(&gc_handle);
        drop(gc_handle);
        self.insert_weak(gc_weak).map(Some)
    }

    /// Attempts to upgrade weak handle `weak_id` to a live strong wire key on a
    /// `RUNNING` mutator (`H2`), preserving 1:1 identity via `GcRootTable` ->
    /// `RootId` -> `FfiInner.by_root`. Zero nested locks.
    pub fn upgrade_on_worker(
        &self,
        worker: &mut OSWorker,
        weak_id: u64,
    ) -> Result<UpgradeResult, String> {
        let Some(gc_weak) = self.resolve_weak(weak_id) else {
            return Ok(UpgradeResult::Unknown);
        };
        let Some(gc_handle) = worker.upgrade_root(&gc_weak) else {
            drop(gc_weak);
            return Ok(UpgradeResult::Collected);
        };
        drop(gc_weak);
        self.issue(gc_handle).map(UpgradeResult::Live)
    }

    /// Number of currently live strong wire keys.
    pub fn strong_count(&self) -> usize {
        self.lock().strong.len()
    }

    /// Alias for [`Self::strong_count`].
    pub fn len(&self) -> usize {
        self.strong_count()
    }

    /// Number of currently live weak wire keys.
    pub fn weak_count(&self) -> usize {
        self.lock().weak.len()
    }

    /// Alias for [`Self::weak_count`].
    pub fn weak_len(&self) -> usize {
        self.weak_count()
    }

    /// Sum of host refcounts across all live strong handles (for `baml_lib_stats`).
    pub fn counts(&self) -> u64 {
        self.lock()
            .strong
            .values()
            .map(|r| u64::from(r.count))
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.strong_count() == 0
    }
}

#[cfg(test)]
mod tests {
    use bex2_heap::Mutator;

    use super::*;

    #[test]
    fn captured_handles_survive_immediate_release_and_gc() {
        let mut mutator = Mutator::standalone(32 * 1024);
        let t = HandleTable::new(3);
        let h1 = mutator.root(Value::int(11));
        let a = t.issue(h1).unwrap();

        let cap1 = t.capture(&[a, a, 12345]);
        let cap2 = t.capture(&[a]);
        assert!(cap1.get(a).is_some());
        assert!(cap1.get(12345).is_none());

        // Host immediately releases `a`: `a` is immediately unknown for new calls,
        // while `cap1` and `cap2` still hold live `GcHandle` clones!
        assert!(t.release(a));
        assert!(!t.release(a));
        assert!(!t.contains(a));
        assert!(t.resolve(a).is_none());
        assert_eq!(t.strong_count(), 0);
        assert_eq!(mutator.heap().roots().strong_count(), 1);

        // Late capture after release yields None.
        let late = t.capture(&[a]);
        assert!(late.get(a).is_none());

        // Earlier captures still resolve to the live Value.
        assert_eq!(
            mutator.resolve_root(cap1.get(a).unwrap()).as_int(),
            Some(11)
        );
        drop(cap1);
        assert_eq!(mutator.heap().roots().strong_count(), 1);
        assert_eq!(
            mutator.resolve_root(cap2.get(a).unwrap()).as_int(),
            Some(11)
        );
        drop(cap2);
        // Dropping last capture frees the Layer 1 GC root slot automatically!
        assert_eq!(mutator.heap().roots().strong_count(), 0);
    }

    #[test]
    fn stale_unknown_and_cross_init_handles_are_refused() {
        let mut mutator = Mutator::standalone(32 * 1024);
        let first = HandleTable::new(1);
        let second = HandleTable::new(2);

        let a = first.issue(mutator.root(Value::int(1))).unwrap();
        let b = second.issue(mutator.root(Value::int(2))).unwrap();

        // Same monotonic_seq (1), different 23-bit library tags.
        assert_eq!(a & SEQ_MASK, 1);
        assert_eq!(b & SEQ_MASK, 1);
        assert_ne!(a, b);
        assert!(second.resolve(a).is_none());
        assert!(!second.release(a));
        assert_eq!(
            mutator.resolve_root(&second.resolve(b).unwrap()).as_int(),
            Some(2)
        );

        assert!(first.release(a));
        assert!(!first.release(a));
        assert!(first.resolve(a).is_none());
        assert!(first.resolve(0).is_none());
        assert!(first.resolve(u64::MAX).is_none());

        // Re-issuing gets monotonic_seq 2 (never collides with stale key `a`).
        let c = first.issue(mutator.root(Value::int(3))).unwrap();
        assert_eq!(c & SEQ_MASK, 2);
        assert_ne!(c, a);
        assert!(first.release(c));
        assert!(second.release(b));
        assert_eq!(mutator.heap().roots().strong_count(), 0);
    }

    #[test]
    fn one_object_deduplicates_by_root_id_across_gc_and_weak_upgrade() {
        let mut worker = OSWorker::with_initial_heap_size(
            0,
            bex2_heap::StackMaps::empty(),
            std::ptr::null(),
            64 * 1024,
        );
        let val = worker.alloc_string_val("layer2-handle-dedup-test-string-over-29-bytes");
        let t = HandleTable::new(4);

        let a = t.issue_value(&mut worker, val).unwrap();
        let a2 = t.issue_value(&mut worker, val).unwrap();
        assert_eq!(a, a2, "1:1 wire key per RootId");
        assert_eq!((t.strong_count(), t.counts()), (1, 2));
        assert_eq!(t.same(a, a2), Some(true));

        // Weak handle bit separation: weak ops reject strong key, strong ops reject weak key.
        let w = t.downgrade_on_worker(&mut worker, a).unwrap().unwrap();
        assert_ne!(w & WEAK_BIT, 0);
        assert_eq!(a & WEAK_BIT, 0);
        assert!(!t.release(w));
        assert!(!t.weak_release(a));
        assert!(t.resolve(w).is_none());
        assert!(t.resolve_weak(a).is_none());
        assert_eq!(t.weak_count(), 1);

        // Trigger a moving GC; strong and weak handles must keep working seamlessly!
        worker.collect_major(0);
        let moved_val = t.resolve_value(&worker, a).unwrap();
        assert_eq!(
            t.issue_value(&mut worker, moved_val).unwrap(),
            a,
            "1:1 wire key survives moving GC"
        );
        assert_eq!(t.counts(), 3);

        // Upgrade while strong handle is live returns the exact same strong key!
        assert_eq!(
            t.upgrade_on_worker(&mut worker, w).unwrap(),
            UpgradeResult::Live(a)
        );
        assert_eq!(t.counts(), 4);

        // Release all 4 strong counts -> key forgotten; GC collects the string -> upgrade returns Collected!
        for _ in 0..4 {
            assert!(t.release(a));
        }
        assert!(!t.contains(a));
        assert_eq!(t.strong_count(), 0);
        worker.collect_major(0);
        assert_eq!(
            t.upgrade_on_worker(&mut worker, w).unwrap(),
            UpgradeResult::Collected
        );
        assert!(t.weak_release(w));
        assert!(!t.weak_release(w));
        assert_eq!(t.weak_count(), 0);
        assert_eq!(worker.heap().roots().strong_count(), 0);
        assert_eq!(worker.heap().roots().weak_count(), 0);
    }
}
