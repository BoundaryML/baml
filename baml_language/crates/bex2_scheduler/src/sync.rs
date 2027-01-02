use std::{
    cell::UnsafeCell,
    collections::{HashMap, VecDeque},
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering, fence},
    },
};

use bex2_heap::RootVisitor;
use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, ThinPtr, TraceRustPayload, Value, atomic_load_u128_relaxed,
};

use crate::{
    scheduler::{SchedulerWakeGate, monotonic_now_ns},
    sync_primitives::{
        AtomicPtr as LoomAtomicPtr, AtomicU32 as LoomAtomicU32, FastMutex,
        Ordering as LoomOrdering, SpinLock,
    },
    task::BexTask,
};

/// Atomically snapshots `(len, storage_ptr)` from an [`ArrayObject`] and emits
/// an `Acquire` fence so subsequent element reads synchronize with concurrent
/// `Array` growth/publication stores.
#[inline]
pub unsafe fn snapshot_array_len_and_storage(
    arr: *const ArrayObject,
) -> (usize, ThinPtr<ArrayStorageObject>) {
    // SAFETY: Caller guarantees `arr` is a valid aligned `ArrayObject` pointer.
    let raw = unsafe { atomic_load_u128_relaxed((&raw const (*arr).len).cast::<u128>()) };
    fence(Ordering::Acquire);
    #[allow(clippy::cast_possible_truncation)]
    let len = raw as usize;
    #[allow(clippy::cast_possible_truncation)]
    let storage_addr = (raw >> 64) as usize;
    // SAFETY: Non-null `ArrayStorageObject` address loaded atomically with `len`.
    let storage = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(storage_addr as *mut ())) };
    (len, storage)
}

pub const CANCEL_SHARD_COUNT: usize = 8;

pub const CANCEL_INLINE_MAX: u16 = 8;

const CANCEL_SHARD_NONE: u8 = 0xFE;
const CANCEL_SHARD_INLINE: u8 = 0xFF;

const CANCEL_FLAG_CANCELLED: u32 = 1 << 0;
const CANCEL_FLAG_SHARDED: u32 = 1 << 1;
const CANCEL_FLAG_DEAD: u32 = 1 << 2;

/// One 128-byte cache-line-aligned intrusive doubly-linked child list shard.
///
/// Indexed by `worker_slot & 7` so high-fanout parents (e.g., 20k+ tasks or an
/// HTTP accept loop) incur zero cross-core spinlock contention on spawn/exit.
#[repr(C, align(128))]
pub struct PaddedChildShard {
    lock: SpinLock,
    head: UnsafeCell<*mut CancelNode>,
    count: UnsafeCell<usize>,
}

// SAFETY: `head` and `count` are exclusively accessed while holding `self.lock`.
unsafe impl Send for PaddedChildShard {}
// SAFETY: Concurrent access is synchronized by `self.lock`.
unsafe impl Sync for PaddedChildShard {}

impl PaddedChildShard {
    fn new() -> Self {
        Self {
            lock: SpinLock::new(),
            head: UnsafeCell::new(ptr::null_mut()),
            count: UnsafeCell::new(0),
        }
    }
}

struct CancelParentLink {
    parent: *mut CancelNode,
    parent_gen: u32,
    parent_shard: u8,
    ext_tokens: Vec<Arc<CancelTokenInner>>,
}

struct CancelListLinks {
    prev: *mut CancelNode,
    next: *mut CancelNode,
}

struct CancelInlineChildren {
    head: *mut CancelNode,
    count: u16,
}

pub struct FinishCancelOutcome {
    pub escaped_children: Vec<(*mut CancelNode, u32)>,
    pub grandparent: (*mut CancelNode, u32),
    pub ext_tokens: Vec<Arc<CancelTokenInner>>,
    pub was_cancelled: bool,
}

/// Inline intrusive cancellation node embedded directly in [`BexTask`].
///
/// Strict lock hierarchy (guarantees deadlock freedom):
/// - Level 1: `CancelTokenInner::state` (only when explicit user tokens exist)
/// - Level 2: `parent.lock`
/// - Level 3: `parent.shards[s].lock` (locked in ascending `0..8` order when scanning all)
/// - Level 4: `child.lock`
///
/// Separate `UnsafeCell`s ensure zero mutable aliasing:
/// - `parent_link` & `inline_children` are guarded strictly by `self.lock`.
/// - `list_links` (`prev`/`next`) are guarded strictly by the owning parent's list lock
///   (`parent.lock` if inline, or `parent.shards[s].lock` if sharded).
pub struct CancelNode {
    /// Atomic `CANCELLED | SHARDED | DEAD` flags (`SeqCst` on cancel/check for ARM64 Dekker).
    flags: LoomAtomicU32,
    /// Active generation of the owning `BexTask` (updated under `self.lock`).
    generation: LoomAtomicU32,
    /// Non-moving `*mut BexTask` owning this node (immutable after slab chunk init).
    owner_task: UnsafeCell<*mut BexTask>,
    /// Lazily allocated 8-shard table; once allocated on a slab slot, kept for
    /// the slab's lifetime so concurrent child unlinks never UAF `shards[s].lock`.
    shards: LoomAtomicPtr<[PaddedChildShard; CANCEL_SHARD_COUNT]>,
    /// Per-node spinlock (Level 2 as parent, Level 4 as child).
    lock: SpinLock,
    parent_link: UnsafeCell<CancelParentLink>,
    list_links: UnsafeCell<CancelListLinks>,
    inline_children: UnsafeCell<CancelInlineChildren>,
}

// SAFETY: All interior mutable state is strictly synchronized by the documented
// Level 2 -> Level 3 -> Level 4 lock hierarchy and `flags`/`generation` atomics.
unsafe impl Send for CancelNode {}
// SAFETY: Concurrent access follows the strict lock hierarchy and atomic orderings.
unsafe impl Sync for CancelNode {}

impl Drop for CancelNode {
    fn drop(&mut self) {
        let shards_ptr = self.shards.load(LoomOrdering::Acquire);
        if !shards_ptr.is_null() {
            // SAFETY: `CancelNode::drop` runs only when `BexTaskSlab` drops (after
            // all `OSWorker`s have stopped) or in unit tests after all threads joined.
            unsafe { drop(Box::from_raw(shards_ptr)) };
            self.shards.store(ptr::null_mut(), LoomOrdering::Relaxed);
        }
    }
}

impl CancelNode {
    pub fn new(owner_task: *mut BexTask) -> Self {
        Self {
            flags: LoomAtomicU32::new(CANCEL_FLAG_DEAD),
            generation: LoomAtomicU32::new(1),
            owner_task: UnsafeCell::new(owner_task),
            shards: LoomAtomicPtr::new(ptr::null_mut()),
            lock: SpinLock::new(),
            parent_link: UnsafeCell::new(CancelParentLink {
                parent: ptr::null_mut(),
                parent_gen: 0,
                parent_shard: CANCEL_SHARD_NONE,
                ext_tokens: Vec::new(),
            }),
            list_links: UnsafeCell::new(CancelListLinks {
                prev: ptr::null_mut(),
                next: ptr::null_mut(),
            }),
            inline_children: UnsafeCell::new(CancelInlineChildren {
                head: ptr::null_mut(),
                count: 0,
            }),
        }
    }

    /// Binds `owner_task` once immediately after allocating a non-moving slab chunk.
    ///
    /// # Safety
    /// Must only be called once during slab chunk initialization before `self` is shared.
    #[inline]
    pub unsafe fn set_owner_task(&self, owner_task: *mut BexTask) {
        // SAFETY: Called exclusively during slab chunk initialization.
        unsafe { *self.owner_task.get() = owner_task };
    }

    #[inline]
    pub fn owner_task(&self) -> *mut BexTask {
        // SAFETY: `owner_task` is immutable after slab chunk initialization.
        unsafe { *self.owner_task.get() }
    }

    /// Activates this node for a freshly allocated `BexTask` generation (`new_gen`).
    ///
    /// Preserves any previously allocated 8-shard table (already empty) for zero-alloc reuse.
    #[inline]
    pub fn activate(&self, new_gen: u32) {
        let _g = self.lock.lock();
        // SAFETY: Exclusive access under `self.lock` on a freshly allocated task slot.
        unsafe {
            let pl = &mut *self.parent_link.get();
            pl.parent = ptr::null_mut();
            pl.parent_gen = 0;
            pl.parent_shard = CANCEL_SHARD_NONE;
            pl.ext_tokens.clear();

            let ll = &mut *self.list_links.get();
            ll.prev = ptr::null_mut();
            ll.next = ptr::null_mut();

            let ic = &mut *self.inline_children.get();
            ic.head = ptr::null_mut();
            ic.count = 0;
        }
        // Release publishes `new_gen` and cleared flags before task handle escapes.
        self.generation.store(new_gen, LoomOrdering::Release);
        self.flags.store(0, LoomOrdering::Release);
    }

    /// Returns `true` if cancellation has been requested on this node.
    ///
    /// Uses `SeqCst` so post-`TASK_PARKING` Dekker checks on ARM64 emit `LDAR`
    /// rather than `LDAPR` (preventing reordering before `TASK_PARKING` `STLR`).
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        (self.flags.load(LoomOrdering::SeqCst) & CANCEL_FLAG_CANCELLED) != 0
    }

    #[inline]
    pub fn is_sharded(&self) -> bool {
        (self.flags.load(LoomOrdering::Acquire) & CANCEL_FLAG_SHARDED) != 0
    }

    pub unsafe fn attach_ext_token(
        node: *mut Self,
        node_gen: u32,
        tok: &Arc<CancelTokenInner>,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) -> bool {
        // SAFETY: `node` is a valid non-moving `CancelNode`.
        let n = unsafe { &*node };
        if tok.register_task(n.owner_task(), node_gen) {
            // SAFETY: `node` is valid.
            unsafe { Self::cancel_subtree(node, node_gen, to_wake) };
            return true;
        }
        let mut should_unregister = false;
        {
            let _g = n.lock.lock();
            let flags = n.flags.load(LoomOrdering::Acquire);
            if n.generation.load(LoomOrdering::Acquire) != node_gen
                || (flags & CANCEL_FLAG_DEAD) != 0
            {
                should_unregister = true;
            } else {
                // SAFETY: Protected by `n.lock`.
                unsafe { (*n.parent_link.get()).ext_tokens.push(Arc::clone(tok)) };
            }
        }
        if should_unregister {
            tok.unregister_task(n.owner_task(), node_gen);
            return false;
        }
        // Re-check in case `tok.fire` raced with storing into `ext_tokens`.
        if tok.is_cancelled() {
            // SAFETY: `node` is valid.
            unsafe { Self::cancel_subtree(node, node_gen, to_wake) };
            return true;
        }
        n.is_cancelled()
    }

    /// Pushes `child` onto the front of an intrusive doubly-linked list `head`.
    ///
    /// # Safety
    /// Caller MUST hold the owning parent's list lock (`parent.lock` for inline
    /// or `parent.shards[s].lock` for sharded).
    #[inline]
    unsafe fn list_push(head: &mut *mut Self, child: *mut Self) {
        let old_head = *head;
        // SAFETY: Caller holds the parent's list lock protecting `list_links`.
        unsafe {
            let cl = &mut *(*child).list_links.get();
            cl.prev = ptr::null_mut();
            cl.next = old_head;
            if !old_head.is_null() {
                (*(*old_head).list_links.get()).prev = child;
            }
        }
        *head = child;
    }

    /// Unlinks `child` in $O(1)$ from the intrusive doubly-linked list `head`.
    ///
    /// # Safety
    /// Caller MUST hold the owning parent's list lock and `child` must be in `head`.
    #[inline]
    unsafe fn list_unlink(head: &mut *mut Self, child: *mut Self) {
        // SAFETY: Caller holds the parent's list lock protecting `list_links`.
        unsafe {
            let cl = &mut *(*child).list_links.get();
            let prev = cl.prev;
            let next = cl.next;
            if !prev.is_null() {
                (*(*prev).list_links.get()).next = next;
            } else {
                debug_assert_eq!(*head, child);
                *head = next;
            }
            if !next.is_null() {
                (*(*next).list_links.get()).prev = prev;
            }
            cl.prev = ptr::null_mut();
            cl.next = ptr::null_mut();
        }
    }

    /// Links `child` (`child_gen`) as a child of `parent` (`parent_gen`) using
    /// `worker_slot & 7` when sharded.
    ///
    /// - Zero heap allocation while `parent` has `<= 8` live children.
    /// - Auto-promotes `parent` to 8 cache-line-padded shards when exceeding 8.
    /// - If `parent` is already cancelled, immediately cascades cancellation onto
    ///   `child` (pushing woken tasks into `to_wake`) and returns `true`.
    ///
    /// # Safety
    /// `parent` and `child` must be valid, distinct, non-moving `CancelNode` pointers.
    pub unsafe fn link_child(
        parent: *mut Self,
        parent_gen: u32,
        child: *mut Self,
        child_gen: u32,
        worker_slot: usize,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) -> bool {
        if parent.is_null() || child.is_null() || parent == child {
            return false;
        }
        // SAFETY: Caller guarantees `parent` and `child` are valid non-moving nodes.
        let p = unsafe { &*parent };
        let c = unsafe { &*child };

        let fast_flags = p.flags.load(LoomOrdering::SeqCst);
        if (fast_flags & CANCEL_FLAG_CANCELLED) != 0
            && p.generation.load(LoomOrdering::Acquire) == parent_gen
        {
            // SAFETY: `child` is valid.
            unsafe { Self::cancel_subtree(child, child_gen, to_wake) };
            return true;
        }

        // Sharded fast path: bypass `parent.lock` completely! (Level 3 -> Level 4)
        if (fast_flags & CANCEL_FLAG_SHARDED) != 0 {
            let s = worker_slot & (CANCEL_SHARD_COUNT - 1);
            // Acquire pairs with promotion's Release store of `shards` and `CANCEL_FLAG_SHARDED`.
            let shards_ptr = p.shards.load(LoomOrdering::Acquire);
            if !shards_ptr.is_null() {
                // SAFETY: `shards_ptr` is valid for the slab's entire lifetime.
                let shard = unsafe { &(*shards_ptr)[s] };
                let sg = shard.lock.lock();
                // SeqCst check pairs with `cancel_subtree` / `finish_node` setting
                // `CANCELLED`/`DEAD` before locking shards `0..8`.
                let flags_now = p.flags.load(LoomOrdering::SeqCst);
                let gen_now = p.generation.load(LoomOrdering::Acquire);
                if gen_now == parent_gen && (flags_now & CANCEL_FLAG_CANCELLED) != 0 {
                    drop(sg);
                    // SAFETY: `child` is valid.
                    unsafe { Self::cancel_subtree(child, child_gen, to_wake) };
                    return true;
                }
                if gen_now == parent_gen
                    && (flags_now & CANCEL_FLAG_DEAD) == 0
                    && (flags_now & CANCEL_FLAG_SHARDED) != 0
                {
                    let _cg = c.lock.lock();
                    let c_flags = c.flags.load(LoomOrdering::Acquire);
                    if c.generation.load(LoomOrdering::Acquire) == child_gen
                        && (c_flags & CANCEL_FLAG_DEAD) == 0
                        && (c_flags & CANCEL_FLAG_CANCELLED) == 0
                    {
                        // SAFETY: Holding Level 3 (`shard.lock`) and Level 4 (`c.lock`).
                        unsafe {
                            let cpl = &mut *c.parent_link.get();
                            if cpl.parent.is_null() {
                                Self::list_push(&mut *shard.head.get(), child);
                                *shard.count.get() += 1;
                                cpl.parent = parent;
                                cpl.parent_gen = parent_gen;
                                #[allow(clippy::cast_possible_truncation)]
                                {
                                    cpl.parent_shard = s as u8;
                                }
                            }
                        }
                    }
                    return (c_flags & CANCEL_FLAG_CANCELLED) != 0;
                }
                if gen_now != parent_gen || (flags_now & CANCEL_FLAG_DEAD) != 0 {
                    return c.is_cancelled();
                }
                // Otherwise `SHARDED` was cleared (impossible while same gen is alive); fall through.
            }
        }

        // Inline / promotion path: Level 2 (`p.lock`) -> [Level 3 (`shards[0..8]`)] -> Level 4 (`c.lock`).
        let pg = p.lock.lock();
        let flags_now = p.flags.load(LoomOrdering::SeqCst);
        let gen_now = p.generation.load(LoomOrdering::Acquire);
        if gen_now != parent_gen || (flags_now & CANCEL_FLAG_DEAD) != 0 {
            if gen_now == parent_gen && (flags_now & CANCEL_FLAG_CANCELLED) != 0 {
                drop(pg);
                // SAFETY: `child` is valid.
                unsafe { Self::cancel_subtree(child, child_gen, to_wake) };
                return true;
            }
            return c.is_cancelled();
        }
        if (flags_now & CANCEL_FLAG_CANCELLED) != 0 {
            drop(pg);
            // SAFETY: `child` is valid.
            unsafe { Self::cancel_subtree(child, child_gen, to_wake) };
            return true;
        }
        if (flags_now & CANCEL_FLAG_SHARDED) != 0 {
            // Another worker promoted `parent` while we waited for `p.lock`.
            drop(pg);
            // SAFETY: `parent` and `child` are valid; `SHARDED` is now visible.
            return unsafe {
                Self::link_child(parent, parent_gen, child, child_gen, worker_slot, to_wake)
            };
        }

        // SAFETY: Holding `p.lock`, which exclusively protects `p.inline_children`.
        let ic = unsafe { &mut *p.inline_children.get() };
        if ic.count < CANCEL_INLINE_MAX {
            let _cg = c.lock.lock();
            let c_flags = c.flags.load(LoomOrdering::Acquire);
            if c.generation.load(LoomOrdering::Acquire) == child_gen
                && (c_flags & CANCEL_FLAG_DEAD) == 0
                && (c_flags & CANCEL_FLAG_CANCELLED) == 0
            {
                // SAFETY: Holding Level 2 (`p.lock`) and Level 4 (`c.lock`).
                unsafe {
                    let cpl = &mut *c.parent_link.get();
                    if cpl.parent.is_null() {
                        Self::list_push(&mut ic.head, child);
                        ic.count += 1;
                        cpl.parent = parent;
                        cpl.parent_gen = parent_gen;
                        cpl.parent_shard = CANCEL_SHARD_INLINE;
                    }
                }
            }
            return (c_flags & CANCEL_FLAG_CANCELLED) != 0;
        }

        let mut shards_ptr = p.shards.load(LoomOrdering::Acquire);
        if shards_ptr.is_null() {
            let boxed: Box<[PaddedChildShard; CANCEL_SHARD_COUNT]> =
                Box::new(std::array::from_fn(|_| PaddedChildShard::new()));
            shards_ptr = Box::into_raw(boxed);
            // Release publishes the initialized shard array before `CANCEL_FLAG_SHARDED`.
            p.shards.store(shards_ptr, LoomOrdering::Release);
        }

        // Lock all 8 shards in strict ascending order (Level 2 -> Level 3).
        // SAFETY: `shards_ptr` is non-null and valid for the slab's lifetime.
        let shards_ref = unsafe { &*shards_ptr };
        let _shard_guards = [
            shards_ref[0].lock.lock(),
            shards_ref[1].lock.lock(),
            shards_ref[2].lock.lock(),
            shards_ref[3].lock.lock(),
            shards_ref[4].lock.lock(),
            shards_ref[5].lock.lock(),
            shards_ref[6].lock.lock(),
            shards_ref[7].lock.lock(),
        ];

        let mut cur = ic.head;
        let mut rr = 0usize;
        while !cur.is_null() {
            // SAFETY: Holding `p.lock`, which protects inline `list_links`.
            let next = unsafe { (*(*cur).list_links.get()).next };
            let target_s = rr & (CANCEL_SHARD_COUNT - 1);
            rr += 1;
            // SAFETY: `cur` is a valid linked child; Level 3 -> Level 4 (`cur.lock`).
            let cur_node = unsafe { &*cur };
            let _cur_g = cur_node.lock.lock();
            // SAFETY: Holding `shards_ref[target_s].lock` and `cur_node.lock`.
            unsafe {
                Self::list_push(&mut *shards_ref[target_s].head.get(), cur);
                *shards_ref[target_s].count.get() += 1;
                #[allow(clippy::cast_possible_truncation)]
                {
                    (*cur_node.parent_link.get()).parent_shard = target_s as u8;
                }
            }
            cur = next;
        }
        ic.head = ptr::null_mut();
        ic.count = 0;

        let dst_s = worker_slot & (CANCEL_SHARD_COUNT - 1);
        let child_cancelled = {
            let _cg = c.lock.lock();
            let c_flags = c.flags.load(LoomOrdering::Acquire);
            if c.generation.load(LoomOrdering::Acquire) == child_gen
                && (c_flags & CANCEL_FLAG_DEAD) == 0
                && (c_flags & CANCEL_FLAG_CANCELLED) == 0
            {
                // SAFETY: Holding `shards_ref[dst_s].lock` and `c.lock`.
                unsafe {
                    let cpl = &mut *c.parent_link.get();
                    if cpl.parent.is_null() {
                        Self::list_push(&mut *shards_ref[dst_s].head.get(), child);
                        *shards_ref[dst_s].count.get() += 1;
                        cpl.parent = parent;
                        cpl.parent_gen = parent_gen;
                        #[allow(clippy::cast_possible_truncation)]
                        {
                            cpl.parent_shard = dst_s as u8;
                        }
                    }
                }
            }
            (c_flags & CANCEL_FLAG_CANCELLED) != 0
        };

        // Release publishes all promoted shard entries + `shards_ptr` to sharded fast paths.
        p.flags.fetch_or(CANCEL_FLAG_SHARDED, LoomOrdering::Release);
        child_cancelled
    }

    /// Unlinks `child` in $O(1)$ from its current parent (if still linked),
    /// returning the `(parent, parent_gen)` it was detached from (or `(null, 0)`).
    ///
    /// Strictly obeys Level 2/3 -> Level 4 lock ordering so concurrent parent
    /// cancellation/exit/promotion can never deadlock.
    ///
    /// # Safety
    /// `child` must be a valid non-moving `CancelNode` pointer.
    pub unsafe fn unlink_from_parent(child: *mut Self) -> (*mut Self, u32) {
        if child.is_null() {
            return (ptr::null_mut(), 0);
        }
        // SAFETY: Caller guarantees `child` is valid.
        let c = unsafe { &*child };
        loop {
            let (parent, parent_gen, shard) = {
                let _cg = c.lock.lock();
                // SAFETY: Protected by `c.lock`.
                let pl = unsafe { &*c.parent_link.get() };
                (pl.parent, pl.parent_gen, pl.parent_shard)
            };
            if parent.is_null() {
                return (ptr::null_mut(), 0);
            }
            // SAFETY: Non-moving `CancelNode` in `BexTaskSlab` remains valid to lock.
            let p = unsafe { &*parent };

            if shard == CANCEL_SHARD_INLINE {
                let _pg = p.lock.lock();
                let _cg = c.lock.lock();
                // SAFETY: Holding `p.lock` and `c.lock`.
                let pl = unsafe { &mut *c.parent_link.get() };
                if pl.parent == parent
                    && pl.parent_gen == parent_gen
                    && pl.parent_shard == CANCEL_SHARD_INLINE
                {
                    // SAFETY: Holding `p.lock`, which protects `p.inline_children` and `list_links`.
                    unsafe {
                        let ic = &mut *p.inline_children.get();
                        Self::list_unlink(&mut ic.head, child);
                        ic.count = ic.count.saturating_sub(1);
                    }
                    pl.parent = ptr::null_mut();
                    pl.parent_gen = 0;
                    pl.parent_shard = CANCEL_SHARD_NONE;
                    return (parent, parent_gen);
                }
                // Parent promoted us to a shard or detached us: retry with updated link.
            } else if usize::from(shard) < CANCEL_SHARD_COUNT {
                let shards_ptr = p.shards.load(LoomOrdering::Acquire);
                debug_assert!(!shards_ptr.is_null());
                // SAFETY: `shards_ptr` is non-null and valid for the slab's lifetime.
                let shard_ref = unsafe { &(*shards_ptr)[usize::from(shard)] };
                let _sg = shard_ref.lock.lock();
                let _cg = c.lock.lock();
                // SAFETY: Holding `shard_ref.lock` and `c.lock`.
                let pl = unsafe { &mut *c.parent_link.get() };
                if pl.parent == parent && pl.parent_gen == parent_gen && pl.parent_shard == shard {
                    // SAFETY: Holding `shard_ref.lock`, protecting `shard_ref.head` and `list_links`.
                    unsafe {
                        Self::list_unlink(&mut *shard_ref.head.get(), child);
                        *shard_ref.count.get() = (*shard_ref.count.get()).saturating_sub(1);
                    }
                    pl.parent = ptr::null_mut();
                    pl.parent_gen = 0;
                    pl.parent_shard = CANCEL_SHARD_NONE;
                    return (parent, parent_gen);
                }
                // Parent detached us concurrently: loop will observe `pl.parent.is_null()`.
            } else {
                return (ptr::null_mut(), 0);
            }
        }
    }

    /// Transitions `(root, expected_gen)` to `CANCELLED` (`SeqCst`) and iteratively
    /// cascades cancellation across all inline/sharded descendants, appending every
    /// newly cancelled `(owner_task, gen)` pair to `to_wake`.
    ///
    /// Returns `true` iff `root` transitioned un-cancelled -> cancelled for `expected_gen`.
    ///
    /// # Safety
    /// `root` must be a valid non-moving `CancelNode` pointer.
    pub unsafe fn cancel_subtree(
        root: *mut Self,
        expected_gen: u32,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) -> bool {
        if root.is_null() {
            return false;
        }
        let mut worklist: Vec<(*mut Self, u32)> = Vec::new();
        // SAFETY: Caller guarantees `root` is valid.
        let transitioned =
            unsafe { Self::cancel_single_and_drain(root, expected_gen, to_wake, &mut worklist) };
        if !transitioned {
            return false;
        }
        while let Some((desc, desc_gen)) = worklist.pop() {
            // SAFETY: Every `desc` pushed to `worklist` is a valid non-moving `CancelNode`.
            let _ =
                unsafe { Self::cancel_single_and_drain(desc, desc_gen, to_wake, &mut worklist) };
        }
        true
    }

    unsafe fn cancel_single_and_drain(
        node: *mut Self,
        expected_gen: u32,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
        worklist: &mut Vec<(*mut Self, u32)>,
    ) -> bool {
        // SAFETY: Caller guarantees `node` is a valid non-moving `CancelNode`.
        let n = unsafe { &*node };
        let _ng = n.lock.lock();
        if n.generation.load(LoomOrdering::Acquire) != expected_gen {
            return false;
        }
        // SeqCst fetch_or publishes `CANCELLED` BEFORE scanning shards `0..8`,
        // pairing with sharded `link_child`'s `SeqCst` flag check inside `shard.lock`.
        let prev = n
            .flags
            .fetch_or(CANCEL_FLAG_CANCELLED, LoomOrdering::SeqCst);
        if (prev & CANCEL_FLAG_DEAD) != 0 || (prev & CANCEL_FLAG_CANCELLED) != 0 {
            return false;
        }
        to_wake.push((n.owner_task(), expected_gen));

        if (prev & CANCEL_FLAG_SHARDED) == 0 {
            // SAFETY: Holding `n.lock`.
            let ic = unsafe { &mut *n.inline_children.get() };
            let mut cur = ic.head;
            ic.head = ptr::null_mut();
            ic.count = 0;
            while !cur.is_null() {
                // SAFETY: Holding `n.lock`, protecting inline `list_links`.
                let next = unsafe {
                    let ll = &mut *(*cur).list_links.get();
                    let next = ll.next;
                    ll.prev = ptr::null_mut();
                    ll.next = ptr::null_mut();
                    next
                };
                // SAFETY: `cur` is valid; acquire Level 4 (`cur.lock`).
                let cn = unsafe { &*cur };
                let c_gen = {
                    let _cg = cn.lock.lock();
                    // SAFETY: Protected by `cn.lock`.
                    unsafe {
                        let cpl = &mut *cn.parent_link.get();
                        cpl.parent = ptr::null_mut();
                        cpl.parent_gen = 0;
                        cpl.parent_shard = CANCEL_SHARD_NONE;
                    }
                    cn.generation.load(LoomOrdering::Acquire)
                };
                worklist.push((cur, c_gen));
                cur = next;
            }
        } else {
            let shards_ptr = n.shards.load(LoomOrdering::Acquire);
            if !shards_ptr.is_null() {
                // SAFETY: `shards_ptr` is valid for the slab's lifetime.
                let shards_ref = unsafe { &*shards_ptr };
                for shard in shards_ref {
                    let _sg = shard.lock.lock();
                    // SAFETY: Holding `shard.lock`.
                    let mut cur = unsafe {
                        let head = *shard.head.get();
                        *shard.head.get() = ptr::null_mut();
                        *shard.count.get() = 0;
                        head
                    };
                    while !cur.is_null() {
                        // SAFETY: Holding `shard.lock`, protecting shard `list_links`.
                        let next = unsafe {
                            let ll = &mut *(*cur).list_links.get();
                            let next = ll.next;
                            ll.prev = ptr::null_mut();
                            ll.next = ptr::null_mut();
                            next
                        };
                        // SAFETY: `cur` is valid; acquire Level 4 (`cur.lock`).
                        let cn = unsafe { &*cur };
                        let c_gen = {
                            let _cg = cn.lock.lock();
                            // SAFETY: Protected by `cn.lock`.
                            unsafe {
                                let cpl = &mut *cn.parent_link.get();
                                cpl.parent = ptr::null_mut();
                                cpl.parent_gen = 0;
                                cpl.parent_shard = CANCEL_SHARD_NONE;
                            }
                            cn.generation.load(LoomOrdering::Acquire)
                        };
                        worklist.push((cur, c_gen));
                        cur = next;
                    }
                }
            }
        }

        true
    }

    /// Marks `node` `DEAD`, unlinks it from its parent, detaches any still-live
    /// escaped children, and extracts any attached explicit [`CancelTokenInner`]s.
    ///
    /// Executes `on_mark_dead()` while holding `node.lock` so the caller can
    /// atomically set `BexTask::state = TASK_DEAD` in the same critical section
    /// (eliminating any separate `meta_lock`).
    ///
    /// # Safety
    /// `node` must be a valid non-moving `CancelNode` pointer owned by the finishing task.
    pub unsafe fn finish_node(node: *mut Self, on_mark_dead: impl FnOnce()) -> FinishCancelOutcome {
        // Step 1: Unlink from parent BEFORE locking `node.lock` (preserves Level 2/3 -> Level 4).
        // SAFETY: Caller guarantees `node` is valid.
        let grandparent = unsafe { Self::unlink_from_parent(node) };

        // SAFETY: `node` is valid.
        let n = unsafe { &*node };
        let mut escaped_children = Vec::new();
        let ext_tokens;
        let was_cancelled;
        {
            let _ng = n.lock.lock();
            on_mark_dead();
            // SeqCst publishes `DEAD` BEFORE scanning shards `0..8`, pairing with sharded `link_child`.
            let prev = n.flags.fetch_or(CANCEL_FLAG_DEAD, LoomOrdering::SeqCst);
            was_cancelled = (prev & CANCEL_FLAG_CANCELLED) != 0;
            // SAFETY: Protected by `n.lock`.
            ext_tokens = unsafe { std::mem::take(&mut (*n.parent_link.get()).ext_tokens) };

            if (prev & CANCEL_FLAG_SHARDED) == 0 {
                // SAFETY: Holding `n.lock`.
                let ic = unsafe { &mut *n.inline_children.get() };
                let mut cur = ic.head;
                ic.head = ptr::null_mut();
                ic.count = 0;
                while !cur.is_null() {
                    // SAFETY: Holding `n.lock`, protecting inline `list_links`.
                    let next = unsafe {
                        let ll = &mut *(*cur).list_links.get();
                        let next = ll.next;
                        ll.prev = ptr::null_mut();
                        ll.next = ptr::null_mut();
                        next
                    };
                    // SAFETY: `cur` is valid; Level 2 -> Level 4 (`cur.lock`).
                    let cn = unsafe { &*cur };
                    let c_gen = {
                        let _cg = cn.lock.lock();
                        // SAFETY: Protected by `cn.lock`.
                        unsafe {
                            let cpl = &mut *cn.parent_link.get();
                            cpl.parent = ptr::null_mut();
                            cpl.parent_gen = 0;
                            cpl.parent_shard = CANCEL_SHARD_NONE;
                        }
                        cn.generation.load(LoomOrdering::Acquire)
                    };
                    if !was_cancelled {
                        escaped_children.push((cur, c_gen));
                    }
                    cur = next;
                }
            } else {
                let shards_ptr = n.shards.load(LoomOrdering::Acquire);
                if !shards_ptr.is_null() {
                    // SAFETY: `shards_ptr` is valid for the slab's lifetime.
                    let shards_ref = unsafe { &*shards_ptr };
                    for shard in shards_ref {
                        let _sg = shard.lock.lock();
                        // SAFETY: Holding `shard.lock`.
                        let mut cur = unsafe {
                            let head = *shard.head.get();
                            *shard.head.get() = ptr::null_mut();
                            *shard.count.get() = 0;
                            head
                        };
                        while !cur.is_null() {
                            // SAFETY: Holding `shard.lock`, protecting shard `list_links`.
                            let next = unsafe {
                                let ll = &mut *(*cur).list_links.get();
                                let next = ll.next;
                                ll.prev = ptr::null_mut();
                                ll.next = ptr::null_mut();
                                next
                            };
                            // SAFETY: `cur` is valid; Level 3 -> Level 4 (`cur.lock`).
                            let cn = unsafe { &*cur };
                            let c_gen = {
                                let _cg = cn.lock.lock();
                                // SAFETY: Protected by `cn.lock`.
                                unsafe {
                                    let cpl = &mut *cn.parent_link.get();
                                    cpl.parent = ptr::null_mut();
                                    cpl.parent_gen = 0;
                                    cpl.parent_shard = CANCEL_SHARD_NONE;
                                }
                                cn.generation.load(LoomOrdering::Acquire)
                            };
                            if !was_cancelled {
                                escaped_children.push((cur, c_gen));
                            }
                            cur = next;
                        }
                    }
                }
            }
        }

        FinishCancelOutcome {
            escaped_children,
            grandparent,
            ext_tokens,
            was_cancelled,
        }
    }
}

struct CancelTokenState {
    children: Vec<Weak<CancelTokenInner>>,
    tasks: Vec<(*mut BexTask, u32)>,
}

// SAFETY: `CancelTokenState` is exclusively accessed while holding `CancelTokenInner::state`.
unsafe impl Send for CancelTokenState {}

pub struct CancelTokenInner {
    cancelled: AtomicBool,
    state: Mutex<CancelTokenState>,
}

// SAFETY: Interior state is synchronized by `cancelled` atomic and `state` mutex.
unsafe impl Send for CancelTokenInner {}
// SAFETY: Concurrent access is synchronized by `cancelled` atomic and `state` mutex.
unsafe impl Sync for CancelTokenInner {}

impl CancelTokenInner {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            state: Mutex::new(CancelTokenState {
                children: Vec::new(),
                tasks: Vec::new(),
            }),
        })
    }

    pub fn any(parents: &[Arc<Self>]) -> Arc<Self> {
        let child = Self::new();
        for p in parents {
            Self::link_child(p, &child);
        }
        child
    }

    /// Returns `true` if cancellation has been requested on this token.
    ///
    /// Uses `Ordering::SeqCst` so post-`TASK_PARKING` Dekker checks on ARM64
    /// emit `LDAR` rather than `LDAPR` (which can reorder before prior `STLR`).
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn link_child(parent: &Arc<Self>, child: &Arc<Self>) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        if Arc::ptr_eq(parent, child) {
            return to_wake;
        }
        if parent.is_cancelled() {
            child.fire(&mut to_wake);
            return to_wake;
        }
        let mut guard = parent.state.lock().unwrap();
        if parent.is_cancelled() {
            drop(guard);
            child.fire(&mut to_wake);
            return to_wake;
        }
        if guard.children.len() >= 16 {
            guard.children.retain(|w| w.strong_count() > 0);
        }
        guard.children.push(Arc::downgrade(child));
        to_wake
    }

    pub fn register_task(&self, task: *mut BexTask, task_gen: u32) -> bool {
        if self.is_cancelled() {
            return true;
        }
        let mut guard = self.state.lock().unwrap();
        if self.is_cancelled() {
            return true;
        }
        guard.tasks.push((task, task_gen));
        false
    }

    pub fn unregister_task(&self, task: *mut BexTask, task_gen: u32) {
        let mut guard = self.state.lock().unwrap();
        guard.tasks.retain(|&(t, g)| !(t == task && g == task_gen));
    }

    pub fn fire(self: &Arc<Self>, to_wake: &mut Vec<(*mut BexTask, u32)>) -> bool {
        if self
            .cancelled
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        self.drain_and_cascade(to_wake);
        true
    }

    fn drain_and_cascade(&self, to_wake: &mut Vec<(*mut BexTask, u32)>) {
        let mut stack: Vec<Arc<Self>> = Vec::new();
        {
            let mut guard = self.state.lock().unwrap();
            to_wake.append(&mut guard.tasks);
            for weak in guard.children.drain(..) {
                if let Some(child) = weak.upgrade() {
                    stack.push(child);
                }
            }
        }
        while let Some(node) = stack.pop() {
            if node
                .cancelled
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                continue;
            }
            let mut guard = node.state.lock().unwrap();
            to_wake.append(&mut guard.tasks);
            for weak in guard.children.drain(..) {
                if let Some(child) = weak.upgrade() {
                    stack.push(child);
                }
            }
        }
    }
}

pub struct SemaphoreInner {
    pub id: u64,
    /// `u64`, not `usize`: the program's `int` must read back unchanged on wasm32.
    pub capacity: u64,
    pub active: AtomicUsize,
    pub queued: AtomicUsize,
}

impl SemaphoreInner {
    pub fn new(id: u64, capacity: u64) -> Arc<Self> {
        Arc::new(Self {
            id,
            capacity,
            active: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
        })
    }

    #[inline]
    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    /// Whether `needed` more holders fit beside `active` ones.
    #[inline]
    fn has_room(&self, active: usize, needed: usize) -> bool {
        active.saturating_add(needed) as u64 <= self.capacity
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn queued_count(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }
}

pub struct PermitHold {
    pub semaphore: Arc<SemaphoreInner>,
    pub admitted: AtomicBool,
    pub released: AtomicBool,
    pub waiter: Mutex<Option<(*mut BexTask, u32)>>,
}

unsafe impl Send for PermitHold {}
unsafe impl Sync for PermitHold {}

impl PermitHold {
    #[inline]
    pub fn is_admitted(&self) -> bool {
        self.admitted.load(Ordering::SeqCst)
    }
}

pub struct PermitDropGuard {
    pub hold: Arc<PermitHold>,
    pub coordinator: Arc<SemaphoreCoordinator>,
    pub wake_gate: Arc<SchedulerWakeGate>,
}

impl Drop for PermitDropGuard {
    fn drop(&mut self) {
        let wakes = self.coordinator.release_single(&self.hold);
        // `RustInstanceObject` drops run inside `PendingFinalizers::run_native_drops()`
        // AFTER Stop-The-World GC resumes (or on `Heap::drop`), so waking admitted
        // waiters through `self.wake_gate` is both deadlock-free and UAF-free even
        // after `Scheduler::drop`.
        for (task, task_gen) in wakes {
            unsafe { self.wake_gate.wake_task(task, task_gen) };
        }
    }
}

pub enum PermitHandle {
    Raw(Arc<PermitHold>),
    Guarded(PermitDropGuard),
}

impl PermitHandle {
    #[inline]
    pub fn hold(&self) -> &Arc<PermitHold> {
        match self {
            Self::Raw(h) => h,
            Self::Guarded(g) => &g.hold,
        }
    }
}

enum SemWaitEntry {
    Single(Arc<PermitHold>),
    MultiSpawn {
        semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
        task: *mut BexTask,
        task_gen: u32,
        admitted: Arc<AtomicBool>,
        withdrawn: Arc<AtomicBool>,
    },
}

unsafe impl Send for SemWaitEntry {}
unsafe impl Sync for SemWaitEntry {}

struct SemRegistry {
    next_id: AtomicU64,
    /// Per-semaphore FIFO waiter queues keyed by `SemaphoreInner::id`.
    /// Multi-semaphore waiters are indexed under each required semaphore ID (shared `Arc`)
    /// so release only inspects waiters for the released semaphores (`O(W_s)` instead of `O(W * K)`)
    /// and ungrantable multi-semaphore waiters NEVER block free semaphores!
    waiters_by_sem: Mutex<HashMap<u64, VecDeque<Arc<SemWaitEntry>>>>,
}

/// Coordinates FIFO single- and multi-semaphore admission for a [`crate::Scheduler`].
///
/// The internal lock is held ONLY for per-semaphore counter checks — NEVER
/// across GC, allocations, or BAML execution.
/// Normalized list of `(semaphore, required_slot_count)` pairs sorted by ID.
pub type SemaphoreNeedList = Vec<(Arc<SemaphoreInner>, usize)>;

pub struct SemaphoreCoordinator {
    reg: SemRegistry,
}

unsafe impl Send for SemaphoreCoordinator {}
unsafe impl Sync for SemaphoreCoordinator {}

impl SemaphoreCoordinator {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            reg: SemRegistry {
                next_id: AtomicU64::new(1),
                waiters_by_sem: Mutex::new(HashMap::new()),
            },
        })
    }

    /// Creates a new semaphore with `capacity` slots (`capacity > 0`).
    pub fn create_semaphore(&self, capacity: u64) -> Arc<SemaphoreInner> {
        let id = self.reg.next_id.fetch_add(1, Ordering::Relaxed);
        SemaphoreInner::new(id, capacity)
    }

    pub fn admit_single(&self, sem: &Arc<SemaphoreInner>) -> Arc<PermitHold> {
        let mut map = self.reg.waiters_by_sem.lock().unwrap();
        let active = sem.active.load(Ordering::Relaxed);
        if sem.has_room(active, 1) {
            sem.active.store(active + 1, Ordering::Release);
            return Arc::new(PermitHold {
                semaphore: Arc::clone(sem),
                admitted: AtomicBool::new(true),
                released: AtomicBool::new(false),
                waiter: Mutex::new(None),
            });
        }

        let hold = Arc::new(PermitHold {
            semaphore: Arc::clone(sem),
            admitted: AtomicBool::new(false),
            released: AtomicBool::new(false),
            waiter: Mutex::new(None),
        });
        sem.queued.fetch_add(1, Ordering::Release);
        map.entry(sem.id)
            .or_default()
            .push_back(Arc::new(SemWaitEntry::Single(Arc::clone(&hold))));
        hold
    }

    pub fn register_permit_waiter(
        &self,
        hold: &Arc<PermitHold>,
        task: *mut BexTask,
        task_gen: u32,
    ) -> bool {
        let _map = self.reg.waiters_by_sem.lock().unwrap();
        if hold.admitted.load(Ordering::Acquire) {
            return true;
        }
        *hold.waiter.lock().unwrap() = Some((task, task_gen));
        false
    }

    pub fn release_single(&self, hold: &Arc<PermitHold>) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        let mut map = self.reg.waiters_by_sem.lock().unwrap();
        if hold.released.swap(true, Ordering::AcqRel) {
            return to_wake;
        }
        *hold.waiter.lock().unwrap() = None;

        let sem_id = hold.semaphore.id;
        if hold.admitted.load(Ordering::Acquire) {
            let prev = hold.semaphore.active.fetch_sub(1, Ordering::AcqRel);
            debug_assert!(prev >= 1);
            Self::drain_eligible_for_sems(&mut map, &[sem_id], &mut to_wake);
        } else {
            let mut removed = false;
            if let Some(q) = map.get_mut(&sem_id) {
                q.retain(|entry| match entry.as_ref() {
                    SemWaitEntry::Single(h) if Arc::ptr_eq(h, hold) => {
                        removed = true;
                        false
                    }
                    _ => true,
                });
                if q.is_empty() {
                    map.remove(&sem_id);
                }
            }
            if removed {
                hold.semaphore.queued.fetch_sub(1, Ordering::AcqRel);
            }
        }
        to_wake
    }

    /// Attempts atomic multi-semaphore admission for a spawned task (`Plan.semaphores`).
    ///
    /// Deduplicates repeated semaphores by identity (`(Arc<SemaphoreInner>, 1)`),
    /// matching VM semantics where applying the same semaphore multiple times
    /// (directly or through a composite modifier) still acquires one slot.
    /// Returns `Ok(normalized)` if all required slots were acquired immediately,
    /// or `Err((normalized, admitted_flag))` if the task was queued (holding ZERO
    /// slots while waiting).
    pub fn try_admit_spawn(
        &self,
        raw_sems: &[Arc<SemaphoreInner>],
        task: *mut BexTask,
        task_gen: u32,
    ) -> Result<SemaphoreNeedList, (SemaphoreNeedList, Arc<AtomicBool>)> {
        let mut grouped: Vec<(Arc<SemaphoreInner>, usize)> = Vec::with_capacity(raw_sems.len());
        for s in raw_sems {
            if !grouped.iter().any(|(existing, _)| existing.id == s.id) {
                grouped.push((Arc::clone(s), 1));
            }
        }
        grouped.sort_by_key(|(s, _)| s.id);

        let mut map = self.reg.waiters_by_sem.lock().unwrap();
        let can_admit_now = grouped.iter().all(|(sem, needed)| {
            let active = sem.active.load(Ordering::Relaxed);
            sem.has_room(active, *needed)
        });

        if can_admit_now {
            for (sem, needed) in &grouped {
                sem.active.fetch_add(*needed, Ordering::AcqRel);
            }
            return Ok(grouped);
        }

        for (sem, _) in &grouped {
            sem.queued.fetch_add(1, Ordering::Release);
        }
        let admitted = Arc::new(AtomicBool::new(false));
        let entry = Arc::new(SemWaitEntry::MultiSpawn {
            semaphores: grouped.clone(),
            task,
            task_gen,
            admitted: Arc::clone(&admitted),
            withdrawn: Arc::new(AtomicBool::new(false)),
        });
        for (sem, _) in &grouped {
            map.entry(sem.id).or_default().push_back(Arc::clone(&entry));
        }
        Err((grouped, admitted))
    }

    pub fn cancel_or_withdraw_spawn(
        &self,
        task: *mut BexTask,
        task_gen: u32,
        sems: &[(Arc<SemaphoreInner>, usize)],
        admitted_flag: &Arc<AtomicBool>,
    ) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        let mut map = self.reg.waiters_by_sem.lock().unwrap();
        let mut decremented_queued = false;
        let mut found_in_queue = false;

        for (sem, _) in sems {
            if let Some(q) = map.get_mut(&sem.id) {
                q.retain(|entry| match entry.as_ref() {
                    SemWaitEntry::MultiSpawn {
                        semaphores,
                        task: t,
                        task_gen: g,
                        admitted,
                        withdrawn,
                    } if *t == task && *g == task_gen => {
                        found_in_queue = true;
                        withdrawn.store(true, Ordering::Release);
                        if !decremented_queued && !admitted.load(Ordering::Acquire) {
                            decremented_queued = true;
                            for (s, _) in semaphores {
                                s.queued.fetch_sub(1, Ordering::AcqRel);
                            }
                        }
                        false
                    }
                    _ => true,
                });
                if q.is_empty() {
                    map.remove(&sem.id);
                }
            }
        }

        if !found_in_queue && admitted_flag.swap(false, Ordering::AcqRel) {
            let mut sem_ids = Vec::with_capacity(sems.len());
            for (sem, count) in sems {
                let prev = sem.active.fetch_sub(*count, Ordering::AcqRel);
                debug_assert!(prev >= *count);
                sem_ids.push(sem.id);
            }
            Self::drain_eligible_for_sems(&mut map, &sem_ids, &mut to_wake);
        }
        to_wake
    }

    pub fn release_spawn_semaphores(
        &self,
        sems: &[(Arc<SemaphoreInner>, usize)],
    ) -> Vec<(*mut BexTask, u32)> {
        if sems.is_empty() {
            return Vec::new();
        }
        let mut to_wake = Vec::new();
        let mut map = self.reg.waiters_by_sem.lock().unwrap();
        let mut sem_ids = Vec::with_capacity(sems.len());
        for (sem, count) in sems {
            let prev = sem.active.fetch_sub(*count, Ordering::AcqRel);
            debug_assert!(prev >= *count);
            sem_ids.push(sem.id);
        }
        Self::drain_eligible_for_sems(&mut map, &sem_ids, &mut to_wake);
        to_wake
    }

    fn drain_eligible_for_sems(
        map: &mut HashMap<u64, VecDeque<Arc<SemWaitEntry>>>,
        sem_ids: &[u64],
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) {
        let mut granted_multis: Vec<Arc<SemWaitEntry>> = Vec::new();

        for &sem_id in sem_ids {
            let Some(queue) = map.get_mut(&sem_id) else {
                continue;
            };
            let mut idx = 0;
            while idx < queue.len() {
                let entry = Arc::clone(&queue[idx]);
                match entry.as_ref() {
                    SemWaitEntry::Single(hold) => {
                        if hold.released.load(Ordering::Acquire)
                            || hold.admitted.load(Ordering::Acquire)
                        {
                            queue.remove(idx);
                            continue;
                        }
                        let active = hold.semaphore.active.load(Ordering::Relaxed);
                        if hold.semaphore.has_room(active, 1) {
                            hold.semaphore.active.store(active + 1, Ordering::Release);
                            hold.semaphore.queued.fetch_sub(1, Ordering::AcqRel);
                            hold.admitted.store(true, Ordering::SeqCst);
                            if let Some(target) = hold.waiter.lock().unwrap().take() {
                                to_wake.push(target);
                            }
                            queue.remove(idx);
                        } else {
                            break;
                        }
                    }
                    SemWaitEntry::MultiSpawn {
                        semaphores,
                        task,
                        task_gen,
                        admitted,
                        withdrawn,
                    } => {
                        if withdrawn.load(Ordering::Acquire) || admitted.load(Ordering::Acquire) {
                            queue.remove(idx);
                            continue;
                        }
                        let all_fit = semaphores.iter().all(|(s, needed)| {
                            s.has_room(s.active.load(Ordering::Relaxed), *needed)
                        });
                        if all_fit {
                            for (s, needed) in semaphores {
                                s.active.fetch_add(*needed, Ordering::AcqRel);
                                s.queued.fetch_sub(1, Ordering::AcqRel);
                            }
                            admitted.store(true, Ordering::SeqCst);
                            to_wake.push((*task, *task_gen));
                            queue.remove(idx);
                            if semaphores.len() > 1 {
                                granted_multis.push(entry);
                            }
                        } else {
                            idx += 1;
                        }
                    }
                }
            }
            if queue.is_empty() {
                map.remove(&sem_id);
            }
        }

        for granted in granted_multis {
            if let SemWaitEntry::MultiSpawn { semaphores, .. } = granted.as_ref() {
                for (s, _) in semaphores {
                    if let Some(q) = map.get_mut(&s.id) {
                        q.retain(|e| !Arc::ptr_eq(e, &granted));
                        if q.is_empty() {
                            map.remove(&s.id);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChannelWaitStatus {
    Waiting,
    Completed,
    Closed,
    TimedOut,
    Cancelled,
}

struct ChannelWaiterInner {
    status: ChannelWaitStatus,
    slot: Value,
    task: Option<(*mut BexTask, u32)>,
    deadline_ns: u64,
    shielded: bool,
    prev: *const ChannelWaiter,
    next: *const ChannelWaiter,
    in_queue: bool,
}

/// One parked sender or receiver waiting on a [`ChannelInner`].
///
/// Mutable fields inside `inner` are synchronized by the owning `ChannelInner::state`
/// lock (and traced in-place during Stop-The-World GC).
pub struct ChannelWaiter {
    pub is_send: bool,
    /// Mirrors `status != Waiting` (`SeqCst`) for lock-free Dekker re-checks.
    done: AtomicBool,
    #[cfg(debug_assertions)]
    owner_channel: usize,
    inner: UnsafeCell<ChannelWaiterInner>,
}

// SAFETY: `inner` is synchronized by `ChannelInner::state` (and STW GC); `done` is atomic.
unsafe impl Send for ChannelWaiter {}
unsafe impl Sync for ChannelWaiter {}

impl ChannelWaiter {
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn acquire_pooled(
        cached: &mut Option<Arc<Self>>,
        owner_channel: usize,
        is_send: bool,
        slot: Value,
        task: *mut BexTask,
        task_gen: u32,
        deadline_ns: u64,
        shielded: bool,
    ) -> Arc<Self> {
        let _ = owner_channel;
        let fresh = ChannelWaiterInner {
            status: ChannelWaitStatus::Waiting,
            slot,
            task: Some((task, task_gen)),
            deadline_ns,
            shielded,
            prev: ptr::null(),
            next: ptr::null(),
            in_queue: false,
        };
        if let Some(mut w) = cached.take()
            && let Some(w_mut) = Arc::get_mut(&mut w)
        {
            debug_assert!(
                !w_mut.inner.get_mut().in_queue,
                "pooled waiter still queued"
            );
            w_mut.is_send = is_send;
            *w_mut.done.get_mut() = false;
            #[cfg(debug_assertions)]
            {
                w_mut.owner_channel = owner_channel;
            }
            *w_mut.inner.get_mut() = fresh;
            return w;
        }
        Arc::new(Self {
            is_send,
            done: AtomicBool::new(false),
            #[cfg(debug_assertions)]
            owner_channel,
            inner: UnsafeCell::new(fresh),
        })
    }

    #[inline]
    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    #[inline]
    #[allow(clippy::mut_from_ref)]
    unsafe fn data_mut(&self) -> &mut ChannelWaiterInner {
        // SAFETY: Caller holds owning `ChannelInner::state` (or STW GC, or sole consumer post-`done`).
        unsafe { &mut *self.inner.get() }
    }

    #[inline]
    unsafe fn finish_status(&self, status: ChannelWaitStatus) -> Option<(*mut BexTask, u32)> {
        let d = unsafe { self.data_mut() };
        d.status = status;
        let task = d.task.take();
        self.done.store(true, Ordering::SeqCst);
        task
    }

    /// Visits `self.slot` during Stop-The-World GC.
    ///
    /// # Safety
    /// Must only be called during STW GC while all mutators are paused.
    #[inline]
    pub unsafe fn visit_gc_slot(&self, visitor: &mut dyn RootVisitor) {
        let d = unsafe { &mut *self.inner.get() };
        unsafe { visitor.visit_value(&raw mut d.slot, false) };
    }
}

/// Intrusive FIFO doubly-linked waiter queue with $O(1)$ push, pop, and middle unlink.
/// Each queued node owns one strong `Arc<ChannelWaiter>` transferred via `Arc::into_raw`.
struct WaiterQueue {
    head: *const ChannelWaiter,
    tail: *const ChannelWaiter,
    len: usize,
}

impl WaiterQueue {
    const fn new() -> Self {
        Self {
            head: ptr::null(),
            tail: ptr::null(),
            len: 0,
        }
    }

    #[inline]
    fn push_back(&mut self, waiter: Arc<ChannelWaiter>) {
        let raw = Arc::into_raw(waiter);
        unsafe {
            let d = (*raw).data_mut();
            debug_assert!(!d.in_queue, "ChannelWaiter pushed while already queued");
            d.prev = self.tail;
            d.next = ptr::null();
            d.in_queue = true;
            if self.tail.is_null() {
                self.head = raw;
            } else {
                (*self.tail).data_mut().next = raw;
            }
            self.tail = raw;
        }
        self.len += 1;
    }

    #[inline]
    fn unlink_raw(&mut self, raw: *const ChannelWaiter) -> Option<Arc<ChannelWaiter>> {
        unsafe {
            let d = (*raw).data_mut();
            if !d.in_queue {
                return None;
            }
            let (prev, next) = (d.prev, d.next);
            d.prev = ptr::null();
            d.next = ptr::null();
            d.in_queue = false;
            if prev.is_null() {
                self.head = next;
            } else {
                (*prev).data_mut().next = next;
            }
            if next.is_null() {
                self.tail = prev;
            } else {
                (*next).data_mut().prev = prev;
            }
            self.len -= 1;
            Some(Arc::from_raw(raw))
        }
    }

    #[inline]
    fn pop_front(&mut self) -> Option<Arc<ChannelWaiter>> {
        (!self.head.is_null())
            .then(|| self.unlink_raw(self.head))
            .flatten()
    }

    #[inline]
    fn unlink(&mut self, waiter: &ChannelWaiter) {
        let _ = self.unlink_raw(ptr::from_ref(waiter));
    }

    #[inline]
    unsafe fn for_each_stw(&self, mut f: impl FnMut(&ChannelWaiter)) {
        let mut cur = self.head;
        while !cur.is_null() {
            let w = unsafe { &*cur };
            f(w);
            cur = unsafe { (*w.inner.get()).next };
        }
    }
}

impl Drop for WaiterQueue {
    fn drop(&mut self) {
        while self.pop_front().is_some() {}
    }
}

struct ChannelState {
    closed: bool,
    buf: VecDeque<Value>,
    send_waiters: WaiterQueue,
    recv_waiters: WaiterQueue,
}

unsafe impl Send for ChannelState {}

#[derive(Clone, Copy, Debug)]
pub enum TrySendOutcome {
    Sent {
        wake: Option<(*mut BexTask, u32)>,
        stored_in_channel: bool,
    },
    Closed,
    Full,
}

#[derive(Clone, Copy, Debug)]
pub enum TryRecvOutcome {
    Received {
        value: Value,
        wake: Option<(*mut BexTask, u32)>,
        refilled_val: Option<Value>,
    },
    Closed,
    Empty,
}

pub(crate) enum WaiterPollResult {
    Completed { value: Value },
    Closed,
    TimedOut,
    Cancelled,
    StillWaiting,
}

pub struct ChannelInner {
    /// `u64`, not `usize`, for the reason given on [`SemaphoreInner::capacity`].
    pub capacity: Option<u64>,
    state: FastMutex<ChannelState>,
    /// Active [`Sender`] handle count (`0` until `Channel.sender()` is called).
    sender_count: AtomicUsize,
    /// Number of live `Channel<T>` handles sharing this channel (`new` starts at 1, `clone`
    /// increments, deterministic handle drop decrements and drains buffered items when hitting 0).
    live_handles: AtomicUsize,
    /// Generational Minor-GC dirty countdown (`0` = clean, `1` = scanned once, `2` = fresh Nursery ref).
    pub gc_nursery_dirty: AtomicU8,
}

unsafe impl Send for ChannelInner {}
unsafe impl Sync for ChannelInner {}

#[inline]
fn deadline_has_elapsed(deadline_ns: u64, cached_now: &mut Option<u64>) -> bool {
    deadline_ns != 0
        && deadline_ns != u64::MAX
        && *cached_now.get_or_insert_with(monotonic_now_ns) >= deadline_ns
}

impl ChannelInner {
    fn new_inner(capacity: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            capacity,
            state: FastMutex::new(ChannelState {
                closed: false,
                buf: VecDeque::with_capacity(capacity.map_or(0, |c| c.min(64) as usize)),
                send_waiters: WaiterQueue::new(),
                recv_waiters: WaiterQueue::new(),
            }),
            sender_count: AtomicUsize::new(0),
            live_handles: AtomicUsize::new(1),
            gc_nursery_dirty: AtomicU8::new(0),
        })
    }

    #[inline]
    pub fn inc_handles(&self) {
        self.live_handles.fetch_add(1, Ordering::Relaxed);
    }

    /// Decrements the handle count; if this was the last live handle (`1 -> 0`), drains and
    /// returns all buffered values (clearing `st.buf` so GC never traces stale items) so the
    /// caller can drop them deterministically.
    #[inline]
    pub fn release_handle(&self) -> Option<Vec<Value>> {
        if self.live_handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut st = self.state.lock();
            if st.buf.is_empty() {
                Some(Vec::new())
            } else {
                Some(st.buf.drain(..).collect())
            }
        } else {
            None
        }
    }

    #[inline]
    pub fn mark_buffered_nursery_dirty(&self, heap: &bex2_heap::Heap) {
        let st = self.state.lock();
        for &v in &st.buf {
            if v.is_object() {
                // SAFETY: `self` is owned by a live `Arc<ChannelInner>`.
                unsafe { heap.mark_traced_payload_ref_dirty_if_nursery(self, v) };
            }
        }
    }

    /// Creates a bounded (`capacity >= 1`) or rendezvous (`capacity == 0`) channel.
    pub fn bounded(capacity: u64) -> Arc<Self> {
        Self::new_inner(Some(capacity))
    }

    pub fn unbounded() -> Arc<Self> {
        Self::new_inner(None)
    }

    #[inline]
    pub fn capacity(&self) -> Option<u64> {
        self.capacity
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.state.lock().buf.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn is_closed(&self) -> bool {
        self.state.lock().closed
    }

    #[cfg(test)]
    pub(crate) fn recv_waiter_count(&self) -> usize {
        self.state.lock().recv_waiters.len
    }

    #[inline]
    pub fn inc_senders(&self) {
        self.sender_count.fetch_add(1, Ordering::Relaxed);
    }

    /// Decrements the active `Sender<T>` handle count and returns `true` when
    /// the last sender is dropped (`1 -> 0`).
    #[inline]
    pub fn dec_senders(&self) -> bool {
        let prev = self.sender_count.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(prev > 0, "ChannelInner::dec_senders underflow");
        prev == 1
    }

    #[inline]
    pub fn send_waiter_count(&self) -> usize {
        self.state.lock().send_waiters.len
    }

    #[inline]
    pub fn parked_waiter_count(&self, is_send: bool) -> usize {
        let st = self.state.lock();
        let q = if is_send {
            &st.send_waiters
        } else {
            &st.recv_waiters
        };
        let mut count = 0;
        // SAFETY: Holding `self.state` grants exclusive access to the intrusive queue and its waiters.
        unsafe {
            q.for_each_stw(|w| {
                let d = &*w.inner.get();
                if d.status == ChannelWaitStatus::Waiting
                    && let Some((tp, task_gen)) = d.task
                    && !tp.is_null()
                    && (*tp).state_and_gen(Ordering::Acquire)
                        == (crate::task::TASK_PARKED, task_gen)
                {
                    count += 1;
                }
            });
        }
        count
    }

    fn pop_live_waiter(
        queue: &mut WaiterQueue,
        skipped_wakes: &mut Vec<(*mut BexTask, u32)>,
    ) -> Option<Arc<ChannelWaiter>> {
        let mut cached_now: Option<u64> = None;
        while let Some(w) = queue.pop_front() {
            let d = unsafe { w.data_mut() };
            if d.status != ChannelWaitStatus::Waiting {
                continue;
            }
            let skip_status = if !d.shielded
                && let Some((tp, task_gen)) = d.task
                && !tp.is_null()
                && unsafe {
                    (*tp).generation(Ordering::Acquire) == task_gen && (*tp).is_cancelled()
                } {
                Some(ChannelWaitStatus::Cancelled)
            } else if deadline_has_elapsed(d.deadline_ns, &mut cached_now) {
                Some(ChannelWaitStatus::TimedOut)
            } else {
                None
            };
            if let Some(st) = skip_status {
                d.slot = Value::NULL;
                if let Some(t) = unsafe { w.finish_status(st) } {
                    skipped_wakes.push(t);
                }
                continue;
            }
            return Some(w);
        }
        None
    }

    fn close_queue(queue: &mut WaiterQueue, to_wake: &mut Vec<(*mut BexTask, u32)>) {
        while let Some(w) = queue.pop_front() {
            let d = unsafe { w.data_mut() };
            if d.status == ChannelWaitStatus::Waiting {
                d.slot = Value::NULL;
                if let Some(t) = unsafe { w.finish_status(ChannelWaitStatus::Closed) } {
                    to_wake.push(t);
                }
            }
        }
    }

    fn try_send_locked(
        &self,
        st: &mut ChannelState,
        val: Value,
        skipped_wakes: &mut Vec<(*mut BexTask, u32)>,
    ) -> TrySendOutcome {
        if st.closed {
            return TrySendOutcome::Closed;
        }
        if let Some(rw) = Self::pop_live_waiter(&mut st.recv_waiters, skipped_wakes) {
            unsafe { rw.data_mut() }.slot = val;
            let wake = unsafe { rw.finish_status(ChannelWaitStatus::Completed) };
            return TrySendOutcome::Sent {
                wake,
                stored_in_channel: false,
            };
        }
        if self.capacity.is_none_or(|cap| (st.buf.len() as u64) < cap) {
            st.buf.push_back(val);
            return TrySendOutcome::Sent {
                wake: None,
                stored_in_channel: true,
            };
        }
        TrySendOutcome::Full
    }

    fn try_recv_locked(
        st: &mut ChannelState,
        skipped_wakes: &mut Vec<(*mut BexTask, u32)>,
    ) -> TryRecvOutcome {
        let take_sender = |sw: Arc<ChannelWaiter>| -> (Value, Option<(*mut BexTask, u32)>) {
            let v = std::mem::replace(&mut unsafe { sw.data_mut() }.slot, Value::NULL);
            let wake = unsafe { sw.finish_status(ChannelWaitStatus::Completed) };
            (v, wake)
        };
        if let Some(val) = st.buf.pop_front() {
            let (wake, refilled_val) =
                match Self::pop_live_waiter(&mut st.send_waiters, skipped_wakes) {
                    Some(sw) => {
                        let (sent_val, wake) = take_sender(sw);
                        st.buf.push_back(sent_val);
                        (wake, Some(sent_val))
                    }
                    None => (None, None),
                };
            return TryRecvOutcome::Received {
                value: val,
                wake,
                refilled_val,
            };
        }
        if let Some(sw) = Self::pop_live_waiter(&mut st.send_waiters, skipped_wakes) {
            let (value, wake) = take_sender(sw);
            return TryRecvOutcome::Received {
                value,
                wake,
                refilled_val: None,
            };
        }
        if st.closed {
            TryRecvOutcome::Closed
        } else {
            TryRecvOutcome::Empty
        }
    }

    #[inline]
    pub fn try_send(
        &self,
        val: Value,
        skipped_wakes: &mut Vec<(*mut BexTask, u32)>,
    ) -> TrySendOutcome {
        let val = val.without_borrowed();
        let mut st = self.state.lock();
        self.try_send_locked(&mut st, val, skipped_wakes)
    }

    #[inline]
    pub fn try_recv(&self, skipped_wakes: &mut Vec<(*mut BexTask, u32)>) -> TryRecvOutcome {
        let mut st = self.state.lock();
        Self::try_recv_locked(&mut st, skipped_wakes)
    }

    pub fn close(&self) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        let mut st = self.state.lock();
        if st.closed {
            return to_wake;
        }
        st.closed = true;
        Self::close_queue(&mut st.send_waiters, &mut to_wake);
        if st.buf.is_empty() {
            Self::close_queue(&mut st.recv_waiters, &mut to_wake);
        }
        to_wake
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_send_wait(
        &self,
        val: Value,
        task: *mut BexTask,
        task_gen: u32,
        deadline_ns: u64,
        shielded: bool,
        cached_waiter: &mut Option<Arc<ChannelWaiter>>,
        skipped_wakes: &mut Vec<(*mut BexTask, u32)>,
    ) -> Result<TrySendOutcome, Arc<ChannelWaiter>> {
        let val = val.without_borrowed();
        let mut st = self.state.lock();
        if st.closed {
            return Ok(TrySendOutcome::Closed);
        }
        if deadline_has_elapsed(deadline_ns, &mut None) {
            return Ok(TrySendOutcome::Full);
        }
        match self.try_send_locked(&mut st, val, skipped_wakes) {
            TrySendOutcome::Full => {
                let waiter = ChannelWaiter::acquire_pooled(
                    cached_waiter,
                    ptr::from_ref(self) as usize,
                    true,
                    val,
                    task,
                    task_gen,
                    deadline_ns,
                    shielded,
                );
                st.send_waiters.push_back(Arc::clone(&waiter));
                Err(waiter)
            }
            outcome => Ok(outcome),
        }
    }

    pub(crate) fn begin_recv_wait(
        &self,
        task: *mut BexTask,
        task_gen: u32,
        deadline_ns: u64,
        shielded: bool,
        cached_waiter: &mut Option<Arc<ChannelWaiter>>,
        skipped_wakes: &mut Vec<(*mut BexTask, u32)>,
    ) -> Result<TryRecvOutcome, Arc<ChannelWaiter>> {
        let mut st = self.state.lock();
        if st.closed && st.buf.is_empty() {
            return Ok(TryRecvOutcome::Closed);
        }
        if deadline_has_elapsed(deadline_ns, &mut None) {
            return Ok(TryRecvOutcome::Empty);
        }
        match Self::try_recv_locked(&mut st, skipped_wakes) {
            TryRecvOutcome::Empty => {
                let waiter = ChannelWaiter::acquire_pooled(
                    cached_waiter,
                    ptr::from_ref(self) as usize,
                    false,
                    Value::NULL,
                    task,
                    task_gen,
                    deadline_ns,
                    shielded,
                );
                st.recv_waiters.push_back(Arc::clone(&waiter));
                Err(waiter)
            }
            outcome => Ok(outcome),
        }
    }

    #[inline]
    fn resolve_terminal_status(
        waiter: &ChannelWaiter,
        d: &mut ChannelWaiterInner,
    ) -> Option<WaiterPollResult> {
        Some(match d.status {
            ChannelWaitStatus::Completed => WaiterPollResult::Completed {
                value: if waiter.is_send {
                    Value::NULL
                } else {
                    std::mem::replace(&mut d.slot, Value::NULL)
                },
            },
            ChannelWaitStatus::Closed => WaiterPollResult::Closed,
            ChannelWaitStatus::TimedOut => WaiterPollResult::TimedOut,
            ChannelWaitStatus::Cancelled => WaiterPollResult::Cancelled,
            ChannelWaitStatus::Waiting => return None,
        })
    }

    /// Resolves a woken waiter in `resolve_active_wait`, committing already-completed
    /// handoffs atomically and unlinking still-waiting waiters in $O(1)$ time.
    ///
    /// # Safety
    /// - `waiter` must have been created by [`Self::begin_send_wait`] or
    ///   [`Self::begin_recv_wait`] on this exact `ChannelInner` (`self`).
    /// - Only the single owning task may call this method on `waiter`.
    pub(crate) unsafe fn poll_or_withdraw_waiter(
        &self,
        waiter: &Arc<ChannelWaiter>,
        cancelled: bool,
        timed_out: bool,
    ) -> WaiterPollResult {
        #[cfg(debug_assertions)]
        debug_assert_eq!(
            waiter.owner_channel,
            ptr::from_ref(self) as usize,
            "ChannelWaiter resolved against wrong ChannelInner"
        );

        if waiter.is_done() {
            let d = unsafe { waiter.data_mut() };
            return Self::resolve_terminal_status(waiter, d)
                .unwrap_or(WaiterPollResult::StillWaiting);
        }

        let mut st = self.state.lock();
        let d = unsafe { waiter.data_mut() };
        if let Some(res) = Self::resolve_terminal_status(waiter, d) {
            return res;
        }
        if !cancelled && !timed_out {
            return WaiterPollResult::StillWaiting;
        }
        if waiter.is_send {
            st.send_waiters.unlink(waiter);
        } else {
            st.recv_waiters.unlink(waiter);
        }
        d.slot = Value::NULL;
        let next_status = if cancelled {
            ChannelWaitStatus::Cancelled
        } else {
            ChannelWaitStatus::TimedOut
        };
        let _ = unsafe { waiter.finish_status(next_status) };
        if cancelled {
            WaiterPollResult::Cancelled
        } else {
            WaiterPollResult::TimedOut
        }
    }

    /// Traces a single [`ChannelWaiter`]'s `slot` during Stop-The-World GC.
    ///
    /// # Safety
    /// Must only be called during STW GC while all mutators are paused.
    pub unsafe fn visit_waiter_gc_roots(
        &self,
        waiter: &ChannelWaiter,
        visitor: &mut dyn RootVisitor,
    ) {
        let _guard = self
            .state
            .try_lock()
            .expect("STW GC: ChannelInner::state held across safepoint");
        unsafe { waiter.visit_gc_slot(visitor) };
    }
}

impl TraceRustPayload for ChannelInner {
    unsafe fn visit_roots(&self, visitor: &mut dyn RootVisitor) {
        let mut st = self
            .state
            .try_lock()
            .expect("STW GC: ChannelInner::state held across safepoint");
        for val in &mut st.buf {
            unsafe { visitor.visit_value(&raw mut *val, false) };
        }
        unsafe {
            st.send_waiters.for_each_stw(|sw| sw.visit_gc_slot(visitor));
            st.recv_waiters.for_each_stw(|rw| rw.visit_gc_slot(visitor));
        }
    }

    #[inline]
    fn gc_nursery_dirty(&self) -> &AtomicU8 {
        &self.gc_nursery_dirty
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskIdInner(pub u64);

pub const MUTEX_WAITER_WAITING: u8 = 0;
pub const MUTEX_WAITER_ACQUIRED: u8 = 1;
pub const MUTEX_WAITER_CANCELLED: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutexError {
    AlreadyLocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutexLockOutcome {
    Acquired,
    Contended,
}

pub enum MutexWaitPoll {
    Acquired,
    Cancelled {
        handoff_wake: Option<(*mut BexTask, u32)>,
        skipped_wakes: Vec<(*mut BexTask, u32)>,
    },
    StillWaiting,
}

/// One parked task waiting to acquire a [`MutexInner`].
pub struct MutexWaiter {
    /// Atomic state: [`MUTEX_WAITER_WAITING`] -> [`MUTEX_WAITER_ACQUIRED`] or
    /// [`MUTEX_WAITER_CANCELLED`].
    state: AtomicU8,
    pub task: *mut BexTask,
    pub task_gen: u32,
    pub handle_id: u64,
    pub shielded: bool,
}

// SAFETY: `task` is a non-moving slab pointer validated by `task_gen`; `state` is atomic.
unsafe impl Send for MutexWaiter {}
unsafe impl Sync for MutexWaiter {}

impl MutexWaiter {
    #[inline]
    pub fn state(&self) -> u8 {
        self.state.load(Ordering::SeqCst)
    }

    #[inline]
    pub fn is_done(&self) -> bool {
        self.state() != MUTEX_WAITER_WAITING
    }
}

type MutexWakeList = (Option<(*mut BexTask, u32)>, Vec<(*mut BexTask, u32)>);

struct MutexState {
    value: Value,
    owner: Option<u64>,
    waiters: VecDeque<Arc<MutexWaiter>>,
}

// SAFETY: `value` is GC-traced by `TraceRustPayload`; `waiters` are `Arc<MutexWaiter>`.
unsafe impl Send for MutexState {}

/// Cooperative, GC-traced, non-reentrant mutual-exclusion lock (`baml.Mutex<T>`).
///
/// Waiting for a contended lock parks the calling `BexTask` cooperatively without
/// blocking its `OSWorker`. Re-entrant locking by the current holder returns
/// [`MutexError::AlreadyLocked`].
pub struct MutexInner {
    state: FastMutex<MutexState>,
    /// Number of live `Mutex<T>` handles sharing this lock (`new` starts at 1, `clone` increments,
    /// deterministic handle drop decrements and takes the guarded value when hitting 0).
    live_handles: AtomicUsize,
    /// Generational Minor-GC dirty countdown (`0` = clean, `1` = scanned once, `2` = fresh Nursery ref).
    pub gc_nursery_dirty: AtomicU8,
}

// SAFETY: All interior state is synchronized by `self.state` and `gc_nursery_dirty` is atomic.
unsafe impl Send for MutexInner {}
unsafe impl Sync for MutexInner {}

impl MutexInner {
    pub fn new(value: Value) -> Arc<Self> {
        Arc::new(Self {
            state: FastMutex::new(MutexState {
                value,
                owner: None,
                waiters: VecDeque::new(),
            }),
            live_handles: AtomicUsize::new(1),
            gc_nursery_dirty: AtomicU8::new(0),
        })
    }

    #[inline]
    pub fn inc_handles(&self) {
        self.live_handles.fetch_add(1, Ordering::Relaxed);
    }

    /// Decrements the handle count; if this was the last live handle, extracts and returns
    /// the guarded value (replacing the slot with `Value::NULL`) so the caller can drop it
    /// deterministically.
    #[inline]
    pub fn release_handle(&self) -> Option<Value> {
        if self.live_handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut st = self.state.lock();
            Some(std::mem::replace(&mut st.value, Value::NULL))
        } else {
            None
        }
    }

    /// Lock-free / non-blocking owner read for Stop-The-World inspection
    /// (`TaskReport` and deadlock detection).
    #[inline]
    pub fn owner_stw(&self) -> Option<u64> {
        self.state.try_lock().and_then(|st| st.owner)
    }

    #[inline]
    pub fn load(&self) -> Value {
        self.state.lock().value
    }

    #[inline]
    pub fn store(&self, value: Value) {
        self.state.lock().value = value;
    }

    #[inline]
    pub fn try_lock(&self, caller_id: u64) -> Result<MutexLockOutcome, MutexError> {
        let mut st = self.state.lock();
        if st.owner == Some(caller_id) {
            return Err(MutexError::AlreadyLocked);
        }
        if st.owner.is_none() {
            st.owner = Some(caller_id);
            Ok(MutexLockOutcome::Acquired)
        } else {
            Ok(MutexLockOutcome::Contended)
        }
    }

    pub fn begin_lock_wait(
        &self,
        caller_id: u64,
        task: *mut BexTask,
        task_gen: u32,
        shielded: bool,
    ) -> Result<Option<Arc<MutexWaiter>>, MutexError> {
        let mut st = self.state.lock();
        if st.owner == Some(caller_id) {
            return Err(MutexError::AlreadyLocked);
        }
        if st.owner.is_none() {
            st.owner = Some(caller_id);
            return Ok(None);
        }
        let waiter = Arc::new(MutexWaiter {
            state: AtomicU8::new(MUTEX_WAITER_WAITING),
            task,
            task_gen,
            handle_id: caller_id,
            shielded,
        });
        st.waiters.push_back(Arc::clone(&waiter));
        Ok(Some(waiter))
    }

    fn handoff_next_locked(st: &mut MutexState) -> MutexWakeList {
        let mut skipped_wakes = Vec::new();
        while let Some(w) = st.waiters.pop_front() {
            if w.state.load(Ordering::Acquire) != MUTEX_WAITER_WAITING {
                continue;
            }
            if !w.shielded
                && !w.task.is_null()
                && unsafe {
                    (*w.task).generation(Ordering::Acquire) == w.task_gen
                        && (*w.task).is_cancelled()
                }
            {
                if w.state
                    .compare_exchange(
                        MUTEX_WAITER_WAITING,
                        MUTEX_WAITER_CANCELLED,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
                {
                    skipped_wakes.push((w.task, w.task_gen));
                }
                continue;
            }
            if w.state
                .compare_exchange(
                    MUTEX_WAITER_WAITING,
                    MUTEX_WAITER_ACQUIRED,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                st.owner = Some(w.handle_id);
                let wake = (!w.task.is_null()).then_some((w.task, w.task_gen));
                return (wake, skipped_wakes);
            }
        }
        st.owner = None;
        (None, skipped_wakes)
    }

    /// Releases the lock and hands ownership FIFO to the next live waiter (if any).
    ///
    /// When `caller_id` is `Some(id)`, only unlocks if `owner == Some(id)`.
    pub fn unlock(&self, caller_id: Option<u64>) -> MutexWakeList {
        let mut st = self.state.lock();
        if st.owner.is_none() {
            return (None, Vec::new());
        }
        if let Some(cid) = caller_id
            && st.owner != Some(cid)
        {
            return (None, Vec::new());
        }
        Self::handoff_next_locked(&mut st)
    }

    /// Resolves a woken waiter in `resolve_active_wait`:
    /// - If acquired and not cancelled: confirms ownership.
    /// - If cancelled while still waiting: unlinks waiter cleanly.
    /// - If cancelled AFTER a concurrent unlock handed off the lock to this waiter:
    ///   immediately hands off ownership to the next live waiter (or clears `owner`)
    ///   so the lock is never leaked!
    pub fn poll_or_withdraw_waiter(
        &self,
        waiter: &Arc<MutexWaiter>,
        cancelled: bool,
    ) -> MutexWaitPoll {
        if !cancelled && waiter.state() == MUTEX_WAITER_ACQUIRED {
            return MutexWaitPoll::Acquired;
        }
        let mut st = self.state.lock();
        match waiter.state.load(Ordering::SeqCst) {
            MUTEX_WAITER_ACQUIRED => {
                if !cancelled {
                    return MutexWaitPoll::Acquired;
                }
                waiter.state.store(MUTEX_WAITER_CANCELLED, Ordering::SeqCst);
                let (handoff_wake, skipped_wakes) = if st.owner == Some(waiter.handle_id) {
                    Self::handoff_next_locked(&mut st)
                } else {
                    (None, Vec::new())
                };
                MutexWaitPoll::Cancelled {
                    handoff_wake,
                    skipped_wakes,
                }
            }
            MUTEX_WAITER_CANCELLED => MutexWaitPoll::Cancelled {
                handoff_wake: None,
                skipped_wakes: Vec::new(),
            },
            _ => {
                if !cancelled {
                    return MutexWaitPoll::StillWaiting;
                }
                waiter.state.store(MUTEX_WAITER_CANCELLED, Ordering::SeqCst);
                st.waiters.retain(|w| !Arc::ptr_eq(w, waiter));
                MutexWaitPoll::Cancelled {
                    handoff_wake: None,
                    skipped_wakes: Vec::new(),
                }
            }
        }
    }
}

impl TraceRustPayload for MutexInner {
    unsafe fn visit_roots(&self, visitor: &mut dyn RootVisitor) {
        let mut st = self
            .state
            .try_lock()
            .expect("STW GC: MutexInner::state held across safepoint");
        unsafe { visitor.visit_value(&raw mut st.value, false) };
    }

    #[inline]
    fn gc_nursery_dirty(&self) -> &AtomicU8 {
        &self.gc_nursery_dirty
    }
}

const _: () = assert!(ptr::null::<BexTask>().is_null());

#[cfg(test)]
mod channel_unit_tests {
    use super::*;

    #[test]
    fn expired_rendezvous_sender_is_not_accepted_by_later_recv() {
        let ch = ChannelInner::bounded(0);
        let (mut cached, mut skipped) = (None, Vec::new());
        let future_dl = monotonic_now_ns().saturating_add(60_000_000_000);
        let sw = ch
            .begin_send_wait(
                Value::int(42),
                ptr::null_mut(),
                0,
                future_dl,
                false,
                &mut cached,
                &mut skipped,
            )
            .expect_err("expected rendezvous sender to park");
        unsafe { sw.data_mut() }.deadline_ns = 1;
        assert!(matches!(ch.try_recv(&mut skipped), TryRecvOutcome::Empty));
        assert_eq!(ch.send_waiter_count(), 0);
        assert!(matches!(
            unsafe { ch.poll_or_withdraw_waiter(&sw, false, true) },
            WaiterPollResult::TimedOut
        ));
    }

    #[test]
    fn on_time_committed_handoff_survives_late_timeout_resume() {
        let ch = ChannelInner::unbounded();
        let (mut cached, mut skipped) = (None, Vec::new());
        let future_dl = monotonic_now_ns().saturating_add(60_000_000_000);
        let rw = ch
            .begin_recv_wait(
                ptr::null_mut(),
                0,
                future_dl,
                false,
                &mut cached,
                &mut skipped,
            )
            .expect_err("expected receiver to park");
        assert!(matches!(
            ch.try_send(Value::int(77), &mut skipped),
            TrySendOutcome::Sent { .. }
        ));
        assert!(matches!(
            unsafe { ch.poll_or_withdraw_waiter(&rw, false, true) },
            WaiterPollResult::Completed { value } if value.as_int() == Some(77)
        ));
        assert!(ch.is_empty());
    }

    #[test]
    fn closed_and_drained_channel_never_resurrects_items_after_receiver_cancel() {
        let ch = ChannelInner::bounded(1);
        let (mut cached, mut skipped) = (None, Vec::new());
        let rw = ch
            .begin_recv_wait(
                ptr::null_mut(),
                0,
                u64::MAX,
                false,
                &mut cached,
                &mut skipped,
            )
            .expect_err("expected receiver to park");
        assert!(matches!(
            ch.try_send(Value::int(99), &mut skipped),
            TrySendOutcome::Sent { .. }
        ));
        let _ = ch.close();
        assert!(matches!(ch.try_recv(&mut skipped), TryRecvOutcome::Closed));
        assert!(matches!(
            unsafe { ch.poll_or_withdraw_waiter(&rw, true, false) },
            WaiterPollResult::Completed { value } if value.as_int() == Some(99)
        ));
        assert!(matches!(ch.try_recv(&mut skipped), TryRecvOutcome::Closed));
    }

    #[test]
    fn multiple_committed_handoffs_preserve_fifo_and_o1_middle_unlink_scales() {
        let ch = ChannelInner::unbounded();
        let (mut c1, mut c2, mut skipped) = (None, None, Vec::new());
        let rw1 = ch
            .begin_recv_wait(ptr::null_mut(), 0, u64::MAX, false, &mut c1, &mut skipped)
            .expect_err("rw1 should park");
        let rw2 = ch
            .begin_recv_wait(ptr::null_mut(), 0, u64::MAX, false, &mut c2, &mut skipped)
            .expect_err("rw2 should park");
        assert!(matches!(
            ch.try_send(Value::int(1), &mut skipped),
            TrySendOutcome::Sent { .. }
        ));
        assert!(matches!(
            ch.try_send(Value::int(2), &mut skipped),
            TrySendOutcome::Sent { .. }
        ));
        assert!(matches!(
            unsafe { ch.poll_or_withdraw_waiter(&rw2, true, false) },
            WaiterPollResult::Completed { value } if value.as_int() == Some(2)
        ));
        assert!(matches!(
            unsafe { ch.poll_or_withdraw_waiter(&rw1, true, false) },
            WaiterPollResult::Completed { value } if value.as_int() == Some(1)
        ));
        assert!(ch.is_empty());

        let rch = ChannelInner::bounded(0);
        let waiters: Vec<_> = (0..1000i64)
            .map(|i| {
                rch.begin_send_wait(
                    Value::int(i),
                    ptr::null_mut(),
                    0,
                    u64::MAX,
                    false,
                    &mut None,
                    &mut skipped,
                )
                .expect_err("sender should park")
            })
            .collect();
        assert_eq!(rch.send_waiter_count(), 1000);
        for (i, sw) in waiters.iter().enumerate() {
            if i % 2 == 0 {
                assert!(matches!(
                    unsafe { rch.poll_or_withdraw_waiter(sw, false, true) },
                    WaiterPollResult::TimedOut
                ));
                assert_eq!(Arc::strong_count(sw), 1);
            }
        }
        assert_eq!(rch.send_waiter_count(), 500);
        for expected in (1..1000i64).step_by(2) {
            assert!(matches!(
                rch.try_recv(&mut skipped),
                TryRecvOutcome::Received { value, .. } if value.as_int() == Some(expected)
            ));
        }
        assert_eq!(rch.send_waiter_count(), 0);
    }

    #[test]
    fn mutex_inner_lock_unlock_reentrancy_fifo_and_cancel_race() {
        let m = MutexInner::new(Value::int(10));
        assert_eq!(m.load().as_int(), Some(10));
        m.store(Value::int(20));
        assert_eq!(m.load().as_int(), Some(20));

        // Owner 1 locks, re-entrant lock errors, owner 2 sees Contended.
        assert_eq!(m.try_lock(1), Ok(MutexLockOutcome::Acquired));
        assert_eq!(m.try_lock(1), Err(MutexError::AlreadyLocked));
        assert_eq!(m.try_lock(2), Ok(MutexLockOutcome::Contended));
        assert_eq!(m.owner_stw(), Some(1));

        // Enqueue waiters for owners 2, 3, 4 in FIFO order.
        let w2 = m
            .begin_lock_wait(2, ptr::null_mut(), 1, false)
            .expect("not reentrant")
            .expect("must park");
        let w3 = m
            .begin_lock_wait(3, ptr::null_mut(), 2, false)
            .expect("not reentrant")
            .expect("must park");
        let w4 = m
            .begin_lock_wait(4, ptr::null_mut(), 3, false)
            .expect("not reentrant")
            .expect("must park");

        // Owner 3 cancels while still waiting -> cleanly unlinked.
        assert!(matches!(
            m.poll_or_withdraw_waiter(&w3, true),
            MutexWaitPoll::Cancelled {
                handoff_wake: None,
                ..
            }
        ));

        // Owner 1 unlocks -> hands off to owner 2 (skipping cancelled 3!).
        let (_wake, _) = m.unlock(Some(1));
        assert_eq!(m.owner_stw(), Some(2));
        assert_eq!(w2.state(), MUTEX_WAITER_ACQUIRED);

        // Simulate cancel-after-acquire race: owner 2 was already handed the lock,
        // then observes cancellation in `poll_or_withdraw_waiter(..., true)`.
        // Ownership MUST immediately hand off to owner 4!
        assert!(matches!(
            m.poll_or_withdraw_waiter(&w2, true),
            MutexWaitPoll::Cancelled { .. }
        ));
        assert_eq!(m.owner_stw(), Some(4));
        assert_eq!(w4.state(), MUTEX_WAITER_ACQUIRED);
        assert!(matches!(
            m.poll_or_withdraw_waiter(&w4, false),
            MutexWaitPoll::Acquired
        ));

        // Owner 4 unlocks -> lock is free.
        let (wake, _) = m.unlock(Some(4));
        assert_eq!(wake, None);
        assert_eq!(m.owner_stw(), None);
        assert_eq!(m.try_lock(5), Ok(MutexLockOutcome::Acquired));
    }

    #[test]
    fn mutex_gc_traces_inner_nursery_value_and_clone_shares_state() {
        use std::{
            alloc::{Layout, alloc_zeroed, dealloc},
            ptr::NonNull,
        };

        use bex2_abi::{OSWorker, Runtime, value_to_parts};
        use bex2_heap::{StackMaps, class_alloc_size, read_string_str};
        use bex2_heap_types::{
            ArenaList, ArenaMap, ArenaOption, ClassKind, ClassObject, ObjectLayout,
            RustPayloadKind, SharedStr, TombstoneObject, TypeTag, write_header,
        };

        let size = class_alloc_size(0);
        let layout = Layout::from_size_align(size, 16).unwrap();
        let raw_cls = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
        let prefix = ptr::slice_from_raw_parts_mut(raw_cls.cast::<TombstoneObject>().as_ptr(), 0)
            as *mut ClassObject;
        unsafe {
            write_header(raw_cls.as_ptr(), ObjectLayout::Class);
            (&raw mut (*prefix).field_count).write(0);
            (&raw mut (*prefix).type_args).write(1);
            (&raw mut (*prefix).kind).write(ClassKind::RUST);
            (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(200));
            (&raw mut (*prefix).name).write(SharedStr::from("TestMtx"));
            (&raw mut (*prefix).package).write(None);
            (&raw mut (*prefix).namespace_path).write(None);
            (&raw mut (*prefix).methods).write(ArenaMap::empty());
            (&raw mut (*prefix).drop_hook).write(ArenaOption::None);
            (&raw mut (*prefix).tags).write(ArenaList::empty());
            (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
        }

        let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
        let mut w = OSWorker::new(Arc::clone(&rt));
        let unknown_ty = w.sentinels().unknown_type;

        let init = w.alloc_string_val("mutex_gc_initial_nursery");
        let (ih, ip) = value_to_parts(init);
        let mut mtx = Value::NULL;
        unsafe {
            crate::baml_rt_mutex_new(
                &raw mut *w,
                raw_cls.as_ptr().cast_const(),
                unknown_ty.addr().as_ptr().cast(),
                ih,
                ip,
                &raw mut mtx,
            );
        }
        let r_mtx = w.push_root(mtx);

        // Promote Mutex RustInstanceObject to Old-Gen.
        for _ in 0..4 {
            w.collect(0);
        }
        w.collect(1);

        // Store a brand-new Nursery string into the Old-Gen Mutex (no stack root on string!).
        let fresh = w.alloc_string_val("mutex_gc_updated_nursery_value");
        let mtx_val = w.get_root(r_mtx);
        unsafe { crate::mutex_store(&mut w, mtx_val, fresh) };

        // Minor + Major GC must trace `MutexInner` via `gc_nursery_dirty` and keep `fresh` alive!
        w.collect(0);
        w.collect(1);

        let mtx_val = w.get_root(r_mtx);
        let loaded = unsafe { crate::mutex_load(&mut w, mtx_val) };
        assert_eq!(
            unsafe { read_string_str(loaded) },
            Some("mutex_gc_updated_nursery_value")
        );

        // Clone shares the same `Arc<MutexInner>`.
        let (mh, mp) = value_to_parts(w.get_root(r_mtx));
        let mut cloned = Value::NULL;
        unsafe { crate::baml_rt_mutex_clone(&raw mut *w, mh, mp, &raw mut cloned) };
        unsafe { crate::mutex_store(&mut w, cloned, Value::int(777)) };

        let mtx_val = w.get_root(r_mtx);
        let loaded2 = unsafe { crate::mutex_load(&mut w, mtx_val) };
        assert_eq!(loaded2.as_int(), Some(777));

        unsafe {
            ptr::drop_in_place(&raw mut (*prefix).name);
            dealloc(raw_cls.as_ptr(), layout);
        }
    }

    #[cfg(all(
        not(stackless),
        any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))
    ))]
    mod stackful_ownership_tests {
        use std::{
            alloc::{Layout, alloc_zeroed, dealloc},
            ptr::{self, NonNull},
            sync::{
                Arc, Mutex as StdMutex,
                atomic::{AtomicBool, AtomicUsize, Ordering},
            },
        };

        use bex2_abi::{OSWorker, Runtime, value_to_parts};
        use bex2_heap::{StackMaps, class_alloc_size};
        use bex2_heap_types::{
            ArenaList, ArenaMap, ArenaOption, ClassKind, ClassObject, ClosureObject, ObjectLayout,
            RustPayloadKind, SharedStr, TombstoneObject, TypeTag, Value, write_header,
        };

        use crate::{
            Scheduler, alloc_rust_task_closure, baml_rt_channel_is_closed,
            baml_rt_channel_last_status, baml_rt_channel_new, baml_rt_channel_sender_dec,
            baml_rt_channel_sender_inc, baml_rt_channel_try_send_fast, baml_rt_future_cancel,
            baml_rt_global_spawn_closure, baml_rt_mutex_new, baml_rt_mutex_unlock, future_status,
            mutex_load, mutex_store, pkg_init::RustTaskTrampolineFn, set_diagnostic_writer,
            task_await_future, task_channel_recv, task_mutex_lock, task_program_init_once,
            task_sleep_ns, task_spawn_simple, task_yield, value_as_future,
        };

        struct DummyClass {
            ptr: NonNull<u8>,
            layout: Layout,
        }

        impl DummyClass {
            fn new(name: &str, type_args: u16) -> Self {
                let size = class_alloc_size(0);
                let layout = Layout::from_size_align(size, 16).unwrap();
                let ptr = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
                let prefix =
                    ptr::slice_from_raw_parts_mut(ptr.cast::<TombstoneObject>().as_ptr(), 0)
                        as *mut ClassObject;
                unsafe {
                    write_header(ptr.as_ptr(), ObjectLayout::Class);
                    (&raw mut (*prefix).field_count).write(0);
                    (&raw mut (*prefix).type_args).write(type_args);
                    (&raw mut (*prefix).kind).write(ClassKind::RUST);
                    (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(201));
                    (&raw mut (*prefix).name).write(SharedStr::from(name));
                    (&raw mut (*prefix).package).write(None);
                    (&raw mut (*prefix).namespace_path).write(None);
                    (&raw mut (*prefix).methods).write(ArenaMap::empty());
                    (&raw mut (*prefix).drop_hook).write(ArenaOption::None);
                    (&raw mut (*prefix).tags).write(ArenaList::empty());
                    (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
                }
                Self { ptr, layout }
            }

            fn as_raw(&self) -> *const u8 {
                self.ptr.as_ptr().cast_const()
            }
        }

        impl Drop for DummyClass {
            fn drop(&mut self) {
                let prefix =
                    ptr::slice_from_raw_parts_mut(self.ptr.cast::<TombstoneObject>().as_ptr(), 0)
                        as *mut ClassObject;
                unsafe {
                    ptr::drop_in_place(&raw mut (*prefix).name);
                    dealloc(self.ptr.as_ptr(), self.layout);
                }
            }
        }

        static TEST_MUTEX_CLS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

        fn leaked_mutex_class_raw() -> *const u8 {
            *TEST_MUTEX_CLS.get_or_init(|| {
                let cls = Box::leak(Box::new(DummyClass::new("SchedTestMtx", 1)));
                cls.as_raw() as usize
            }) as *const u8
        }

        static TEST_CH_CLS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

        fn leaked_channel_class_raw() -> *const u8 {
            *TEST_CH_CLS.get_or_init(|| {
                let cls = Box::leak(Box::new(DummyClass::new("SchedTestCh", 1)));
                cls.as_raw() as usize
            }) as *const u8
        }

        unsafe fn closure_capture(args: *const Value, idx: usize) -> Value {
            let clo_val = unsafe { *args };
            let clo = unsafe { clo_val.as_ptr().unwrap().cast::<ClosureObject>().as_ref() };
            unsafe { clo.captures()[1 + idx].cell.as_ref() }
                .value
                .get_relaxed()
        }

        unsafe fn spawn_rust(
            worker: *mut OSWorker,
            target: RustTaskTrampolineFn,
            caps: &[Value],
        ) -> (*mut OSWorker, Value) {
            let clo = alloc_rust_task_closure(unsafe { &mut *worker }, target, caps);
            unsafe { task_spawn_simple(worker, clo) }
        }

        #[test]
        fn mutex_concurrent_contention_reentrancy_and_cancellation() {
            static IN_CRITICAL: AtomicUsize = AtomicUsize::new(0);
            static OVERLAPS: AtomicUsize = AtomicUsize::new(0);
            static ORDER: StdMutex<Vec<usize>> = StdMutex::new(Vec::new());
            static LOCK_HELD: AtomicBool = AtomicBool::new(false);
            static WAITERS_QUEUED: AtomicUsize = AtomicUsize::new(0);

            // Global root slot 0 holds the shared Mutex; slots 1..=7 hold spawned futures.
            const SLOT_MTX: usize = 0;

            unsafe extern "C" fn contender(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                for _ in 0..10 {
                    let cur_mtx = unsafe { (&*worker).get_global(SLOT_MTX) };
                    worker = unsafe { task_mutex_lock(worker, cur_mtx, false) };
                    assert_eq!(unsafe { (*worker).0.ext.has_exception }, 0);
                    if IN_CRITICAL.fetch_add(1, Ordering::SeqCst) != 0 {
                        OVERLAPS.fetch_add(1, Ordering::SeqCst);
                    }
                    worker = unsafe { task_yield(worker) };
                    let cur_mtx = unsafe { (&*worker).get_global(SLOT_MTX) };
                    let v = unsafe { mutex_load(&mut *worker, cur_mtx) };
                    let next = v.as_int().unwrap() + 1;
                    unsafe { mutex_store(&mut *worker, cur_mtx, Value::int(next)) };
                    IN_CRITICAL.fetch_sub(1, Ordering::SeqCst);
                    let (mh, mp) = value_to_parts(cur_mtx);
                    unsafe { baml_rt_mutex_unlock(worker, mh, mp) };
                }
                unsafe { *out = Value::int(1) };
                worker
            }

            unsafe extern "C" fn reentrant_task(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                worker = unsafe { task_mutex_lock(worker, (&*worker).get_global(SLOT_MTX), false) };
                assert_eq!(unsafe { (*worker).0.ext.has_exception }, 0);
                // Re-entrant lock MUST throw an exception!
                worker = unsafe { task_mutex_lock(worker, (&*worker).get_global(SLOT_MTX), false) };
                let threw = unsafe { (*worker).0.ext.has_exception != 0 };
                unsafe { (*worker).0.ext.has_exception = 0 };
                let (mh, mp) = value_to_parts(unsafe { (&*worker).get_global(SLOT_MTX) });
                unsafe {
                    baml_rt_mutex_unlock(worker, mh, mp);
                    *out = Value::int(i64::from(threw));
                }
                worker
            }

            unsafe extern "C" fn ordered_waiter(
                mut worker: *mut OSWorker,
                args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let id =
                    usize::try_from(unsafe { closure_capture(args, 0) }.as_int().unwrap()).unwrap();
                while !LOCK_HELD.load(Ordering::Acquire) {
                    worker = unsafe { task_yield(worker) };
                }
                WAITERS_QUEUED.fetch_add(1, Ordering::Release);
                worker = unsafe { task_mutex_lock(worker, (&*worker).get_global(SLOT_MTX), false) };
                if unsafe { (*worker).0.ext.has_exception != 0 } {
                    return worker;
                }
                ORDER.lock().unwrap().push(id);
                let (mh, mp) = value_to_parts(unsafe { (&*worker).get_global(SLOT_MTX) });
                unsafe {
                    baml_rt_mutex_unlock(worker, mh, mp);
                    *out = Value::int(id as i64);
                }
                worker
            }

            unsafe extern "C" fn root(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let unknown_ty = unsafe { (&*worker).sentinels().unknown_type };
                let (zh, zp) = value_to_parts(Value::int(0));
                let mut mtx = Value::NULL;
                unsafe {
                    baml_rt_mutex_new(
                        worker,
                        leaked_mutex_class_raw(),
                        unknown_ty.addr().as_ptr().cast(),
                        zh,
                        zp,
                        &raw mut mtx,
                    );
                    (&mut *worker).set_global(SLOT_MTX, mtx);
                }

                // Part 1: 4 concurrent tasks each incrementing 10 times = 40.
                for i in 0..4usize {
                    let (w2, fut) = unsafe { spawn_rust(worker, contender, &[]) };
                    worker = w2;
                    unsafe { (&mut *worker).set_global(1 + i, fut) };
                }
                for i in 0..4usize {
                    let fut = unsafe { (&*worker).get_global(1 + i) };
                    let (w2, _) = unsafe { task_await_future(worker, fut, false) };
                    worker = w2;
                }
                let cur_mtx = unsafe { (&*worker).get_global(SLOT_MTX) };
                let total = unsafe { mutex_load(&mut *worker, cur_mtx) };
                assert_eq!(total.as_int(), Some(40));

                // Part 2: Re-entrancy error inside a task.
                let (w2, rf) = unsafe { spawn_rust(worker, reentrant_task, &[]) };
                worker = w2;
                unsafe { (&mut *worker).set_global(5, rf) };
                let (w2, re_res) =
                    unsafe { task_await_future(worker, (&*worker).get_global(5), false) };
                worker = w2;
                assert_eq!(re_res.as_int(), Some(1), "re-entrant lock must throw");

                // Part 3: Cancellation during lock wait unblocks next waiter cleanly!
                LOCK_HELD.store(false, Ordering::Release);
                WAITERS_QUEUED.store(0, Ordering::Release);
                ORDER.lock().unwrap().clear();

                worker = unsafe { task_mutex_lock(worker, (&*worker).get_global(SLOT_MTX), false) };
                LOCK_HELD.store(true, Ordering::Release);

                let (w2, f_b) = unsafe { spawn_rust(worker, ordered_waiter, &[Value::int(1)]) };
                worker = w2;
                unsafe { (&mut *worker).set_global(6, f_b) };
                while WAITERS_QUEUED.load(Ordering::Acquire) < 1 {
                    worker = unsafe { task_yield(worker) };
                }
                for _ in 0..4 {
                    worker = unsafe { task_yield(worker) };
                }

                let (w2, f_c) = unsafe { spawn_rust(worker, ordered_waiter, &[Value::int(2)]) };
                worker = w2;
                unsafe { (&mut *worker).set_global(7, f_c) };
                while WAITERS_QUEUED.load(Ordering::Acquire) < 2 {
                    worker = unsafe { task_yield(worker) };
                }
                for _ in 0..4 {
                    worker = unsafe { task_yield(worker) };
                }

                // Cancel waiter 1 while it is parked on the Mutex!
                let (bh, bp) = value_to_parts(unsafe { (&*worker).get_global(6) });
                unsafe { baml_rt_future_cancel(worker, bh, bp) };

                // Unlock the Mutex -> waiter 2 MUST acquire and complete!
                let (mh, mp) = value_to_parts(unsafe { (&*worker).get_global(SLOT_MTX) });
                unsafe { baml_rt_mutex_unlock(worker, mh, mp) };

                let (w2, _) = unsafe { task_await_future(worker, (&*worker).get_global(6), false) };
                worker = w2;
                assert_ne!(
                    unsafe { (*worker).0.ext.has_exception },
                    0,
                    "cancelled waiter must fail with cancellation"
                );
                unsafe { (*worker).0.ext.has_exception = 0 };

                let (w2, c_res) =
                    unsafe { task_await_future(worker, (&*worker).get_global(7), false) };
                worker = w2;
                assert_eq!(unsafe { (*worker).0.ext.has_exception }, 0);
                assert_eq!(c_res.as_int(), Some(2));

                unsafe { *out = Value::int(40) };
                worker
            }

            let rt = Runtime::new(16, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
            let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
            sched.detach();
            assert_eq!(res.as_int(), Some(40));
            assert_eq!(OVERLAPS.load(Ordering::SeqCst), 0);
            assert_eq!(*ORDER.lock().unwrap(), vec![2]);
        }

        #[test]
        fn global_spawn_waits_after_root_finishes_and_reports_unobserved_errors() {
            static BG_DONE: AtomicBool = AtomicBool::new(false);
            static DIAGS: StdMutex<Vec<String>> = StdMutex::new(Vec::new());

            fn capture_diag(msg: &str) {
                DIAGS.lock().unwrap().push(msg.to_owned());
            }

            unsafe extern "C" fn bg_ok(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                worker = unsafe { task_sleep_ns(worker, 25_000_000, false) };
                BG_DONE.store(true, Ordering::SeqCst);
                unsafe { *out = Value::int(99) };
                worker
            }

            unsafe extern "C" fn bg_fail(
                worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                _out: *mut Value,
            ) -> *mut OSWorker {
                unsafe {
                    (*worker).throw_panic(bex2_abi::RtPanic::UserPanic("bg_boom"));
                }
                worker
            }

            unsafe extern "C" fn root(
                worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let c1 = alloc_rust_task_closure(unsafe { &mut *worker }, bg_ok, &[]);
                let (h1, p1) = value_to_parts(c1);
                let mut f1 = Value::NULL;
                unsafe { baml_rt_global_spawn_closure(worker, h1, p1, &raw mut f1) };

                let c2 = alloc_rust_task_closure(unsafe { &mut *worker }, bg_fail, &[]);
                let (h2, p2) = value_to_parts(c2);
                let mut f2 = Value::NULL;
                unsafe { baml_rt_global_spawn_closure(worker, h2, p2, &raw mut f2) };

                // Root returns immediately without awaiting f1 or f2!
                unsafe { *out = Value::int(42) };
                worker
            }

            let _diag_guard = crate::scheduler::DIAGNOSTIC_TEST_LOCK.lock().unwrap();
            BG_DONE.store(false, Ordering::SeqCst);
            DIAGS.lock().unwrap().clear();
            set_diagnostic_writer(Some(capture_diag));

            let rt = Runtime::new(2, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
            let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
            let live = sched.live_global_tasks();
            sched.detach();
            set_diagnostic_writer(None);

            assert_eq!(res.as_int(), Some(42));
            assert!(
                BG_DONE.load(Ordering::SeqCst),
                "scheduler must wait for global_spawn task after root finishes"
            );
            assert_eq!(live, 0);
            let diags = DIAGS.lock().unwrap();
            assert!(
                diags.iter().any(|m| m.contains("bg_boom")),
                "expected unobserved background error diagnostic, got: {diags:?}"
            );
        }

        #[test]
        fn deadlock_detector_breaks_mutex_cycle_and_stuck_global_spawn() {
            static BOTH_HOLD_FIRST: AtomicUsize = AtomicUsize::new(0);
            const SLOT_M1: usize = 0;
            const SLOT_M2: usize = 1;
            const SLOT_F1: usize = 2;
            const SLOT_F2: usize = 3;

            unsafe extern "C" fn deadlock_worker(
                mut worker: *mut OSWorker,
                args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let first_slot =
                    usize::try_from(unsafe { closure_capture(args, 0) }.as_int().unwrap()).unwrap();
                let second_slot =
                    usize::try_from(unsafe { closure_capture(args, 1) }.as_int().unwrap()).unwrap();

                worker =
                    unsafe { task_mutex_lock(worker, (&*worker).get_global(first_slot), false) };
                BOTH_HOLD_FIRST.fetch_add(1, Ordering::SeqCst);
                while BOTH_HOLD_FIRST.load(Ordering::SeqCst) < 2 {
                    worker = unsafe { task_yield(worker) };
                }
                // Classic AB-BA deadlock!
                worker =
                    unsafe { task_mutex_lock(worker, (&*worker).get_global(second_slot), false) };
                let (fh, fp) = value_to_parts(unsafe { (&*worker).get_global(first_slot) });
                unsafe {
                    baml_rt_mutex_unlock(worker, fh, fp);
                    *out = Value::NULL;
                }
                worker
            }

            unsafe extern "C" fn deadlock_root(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let unknown_ty = unsafe { (&*worker).sentinels().unknown_type };
                let (zh, zp) = value_to_parts(Value::int(0));
                let mut m1 = Value::NULL;
                let mut m2 = Value::NULL;
                unsafe {
                    baml_rt_mutex_new(
                        worker,
                        leaked_mutex_class_raw(),
                        unknown_ty.addr().as_ptr().cast(),
                        zh,
                        zp,
                        &raw mut m1,
                    );
                    (&mut *worker).set_global(SLOT_M1, m1);
                    baml_rt_mutex_new(
                        worker,
                        leaked_mutex_class_raw(),
                        unknown_ty.addr().as_ptr().cast(),
                        zh,
                        zp,
                        &raw mut m2,
                    );
                    (&mut *worker).set_global(SLOT_M2, m2);
                }

                let (w2, f1) = unsafe {
                    spawn_rust(
                        worker,
                        deadlock_worker,
                        &[Value::int(SLOT_M1 as i64), Value::int(SLOT_M2 as i64)],
                    )
                };
                worker = w2;
                unsafe { (&mut *worker).set_global(SLOT_F1, f1) };

                let (w2, f2) = unsafe {
                    spawn_rust(
                        worker,
                        deadlock_worker,
                        &[Value::int(SLOT_M2 as i64), Value::int(SLOT_M1 as i64)],
                    )
                };
                worker = w2;
                unsafe { (&mut *worker).set_global(SLOT_F2, f2) };

                let (w2, _) =
                    unsafe { task_await_future(worker, (&*worker).get_global(SLOT_F1), false) };
                worker = w2;
                let saw_err1 = unsafe { (*worker).0.ext.has_exception != 0 };
                unsafe { (*worker).0.ext.has_exception = 0 };

                let (w2, _) =
                    unsafe { task_await_future(worker, (&*worker).get_global(SLOT_F2), false) };
                worker = w2;
                let saw_err2 = unsafe { (*worker).0.ext.has_exception != 0 };
                unsafe { (*worker).0.ext.has_exception = 0 };

                unsafe { *out = Value::int(i64::from(saw_err1 || saw_err2)) };
                worker
            }

            BOTH_HOLD_FIRST.store(0, Ordering::SeqCst);
            let rt = Runtime::new(16, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
            let res =
                unsafe { sched.run_rust_root_task(&mut worker, deadlock_root, ptr::null(), 0) };
            sched.detach();
            assert_eq!(
                res.as_int(),
                Some(1),
                "deadlock detector must break AB-BA Mutex cycle with error"
            );

            // Part 2: Stuck global_spawn waiting forever on empty Channel after root exits!
            {
                static STUCK_DIAGS: StdMutex<Vec<String>> = StdMutex::new(Vec::new());
                fn capture_stuck(msg: &str) {
                    STUCK_DIAGS.lock().unwrap().push(msg.to_owned());
                }

                unsafe extern "C" fn stuck_bg(
                    worker: *mut OSWorker,
                    args: *const Value,
                    _argc: usize,
                    _out: *mut Value,
                ) -> *mut OSWorker {
                    let ch = unsafe { closure_capture(args, 0) };
                    let (w2, _) = unsafe { task_channel_recv(worker, ch, false) };
                    w2
                }

                unsafe extern "C" fn stuck_root(
                    worker: *mut OSWorker,
                    _args: *const Value,
                    _argc: usize,
                    out: *mut Value,
                ) -> *mut OSWorker {
                    let mut ch = Value::NULL;
                    unsafe {
                        baml_rt_channel_new(
                            worker,
                            leaked_channel_class_raw(),
                            0,
                            0,
                            0,
                            &raw mut ch,
                        );
                    }
                    let c = alloc_rust_task_closure(unsafe { &mut *worker }, stuck_bg, &[ch]);
                    let (ch_h, ch_p) = value_to_parts(c);
                    let mut fut = Value::NULL;
                    unsafe { baml_rt_global_spawn_closure(worker, ch_h, ch_p, &raw mut fut) };
                    unsafe { *out = Value::int(7) };
                    worker
                }

                let _diag_guard = crate::scheduler::DIAGNOSTIC_TEST_LOCK.lock().unwrap();
                STUCK_DIAGS.lock().unwrap().clear();
                set_diagnostic_writer(Some(capture_stuck));
                let rt2 = Runtime::new(2, StackMaps::empty(), ptr::null());
                let mut worker2 = OSWorker::new(Arc::clone(&rt2));
                let sched2 = Scheduler::with_worker_count(Arc::clone(&rt2), 2);
                let res2 =
                    unsafe { sched2.run_rust_root_task(&mut worker2, stuck_root, ptr::null(), 0) };
                let live2 = sched2.live_global_tasks();
                sched2.detach();
                set_diagnostic_writer(None);

                assert_eq!(res2.as_int(), Some(7));
                assert_eq!(live2, 0);
                let diags = STUCK_DIAGS.lock().unwrap();
                assert!(
                    diags
                        .iter()
                        .any(|m| m.contains("cancelling 1 stuck background task")),
                    "expected stuck background exit diagnostic, got: {diags:?}"
                );
            }
        }

        #[test]
        fn deadlock_detector_breaks_mutex_cycle_despite_background_timer() {
            use std::time::{Duration, Instant};

            static BOTH_HOLD_FIRST: AtomicUsize = AtomicUsize::new(0);
            const SLOT_M1: usize = 0;
            const SLOT_M2: usize = 1;
            const SLOT_F1: usize = 2;
            const SLOT_F2: usize = 3;
            const SLOT_TIMER: usize = 4;

            unsafe extern "C" fn long_sleeper(
                worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let w2 = unsafe { task_sleep_ns(worker, 60_000_000_000, false) };
                unsafe { *out = Value::int(1) };
                w2
            }

            unsafe extern "C" fn deadlock_worker(
                mut worker: *mut OSWorker,
                args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let first_slot =
                    usize::try_from(unsafe { closure_capture(args, 0) }.as_int().unwrap()).unwrap();
                let second_slot =
                    usize::try_from(unsafe { closure_capture(args, 1) }.as_int().unwrap()).unwrap();

                worker =
                    unsafe { task_mutex_lock(worker, (&*worker).get_global(first_slot), false) };
                BOTH_HOLD_FIRST.fetch_add(1, Ordering::SeqCst);
                while BOTH_HOLD_FIRST.load(Ordering::SeqCst) < 2 {
                    worker = unsafe { task_yield(worker) };
                }
                // Classic AB-BA deadlock while an unrelated background timer sleeps 60s.
                worker =
                    unsafe { task_mutex_lock(worker, (&*worker).get_global(second_slot), false) };
                let (fh, fp) = value_to_parts(unsafe { (&*worker).get_global(first_slot) });
                unsafe {
                    baml_rt_mutex_unlock(worker, fh, fp);
                    *out = Value::NULL;
                }
                worker
            }

            unsafe extern "C" fn root(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let unknown_ty = unsafe { (&*worker).sentinels().unknown_type };
                let (zh, zp) = value_to_parts(Value::int(0));
                let mut m1 = Value::NULL;
                let mut m2 = Value::NULL;
                unsafe {
                    baml_rt_mutex_new(
                        worker,
                        leaked_mutex_class_raw(),
                        unknown_ty.addr().as_ptr().cast(),
                        zh,
                        zp,
                        &raw mut m1,
                    );
                    (&mut *worker).set_global(SLOT_M1, m1);
                    baml_rt_mutex_new(
                        worker,
                        leaked_mutex_class_raw(),
                        unknown_ty.addr().as_ptr().cast(),
                        zh,
                        zp,
                        &raw mut m2,
                    );
                    (&mut *worker).set_global(SLOT_M2, m2);
                }

                // Spawn unrelated background timer sleeping for 60 seconds.
                let (w2, timer_fut) = unsafe { spawn_rust(worker, long_sleeper, &[]) };
                worker = w2;
                unsafe { (&mut *worker).set_global(SLOT_TIMER, timer_fut) };

                // Spawn AB-BA Mutex deadlock pair.
                let (w2, f1) = unsafe {
                    spawn_rust(
                        worker,
                        deadlock_worker,
                        &[Value::int(SLOT_M1 as i64), Value::int(SLOT_M2 as i64)],
                    )
                };
                worker = w2;
                unsafe { (&mut *worker).set_global(SLOT_F1, f1) };

                let (w2, f2) = unsafe {
                    spawn_rust(
                        worker,
                        deadlock_worker,
                        &[Value::int(SLOT_M2 as i64), Value::int(SLOT_M1 as i64)],
                    )
                };
                worker = w2;
                unsafe { (&mut *worker).set_global(SLOT_F2, f2) };

                let (w2, _) =
                    unsafe { task_await_future(worker, (&*worker).get_global(SLOT_F1), false) };
                worker = w2;
                let saw_err1 = unsafe { (*worker).0.ext.has_exception != 0 };
                unsafe { (*worker).0.ext.has_exception = 0 };

                let (w2, _) =
                    unsafe { task_await_future(worker, (&*worker).get_global(SLOT_F2), false) };
                worker = w2;
                let saw_err2 = unsafe { (*worker).0.ext.has_exception != 0 };
                unsafe { (*worker).0.ext.has_exception = 0 };

                // Cancel the 60s timer task so the test exits immediately.
                let (th, tp) = value_to_parts(unsafe { (&*worker).get_global(SLOT_TIMER) });
                unsafe { baml_rt_future_cancel(worker, th, tp) };

                unsafe { *out = Value::int(i64::from(saw_err1 || saw_err2)) };
                worker
            }

            BOTH_HOLD_FIRST.store(0, Ordering::SeqCst);
            let rt = Runtime::new(16, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
            let start = Instant::now();
            let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
            let elapsed = start.elapsed();
            sched.detach();
            assert_eq!(
                res.as_int(),
                Some(1),
                "deadlock detector must break AB-BA Mutex cycle even with a 60s background timer"
            );
            assert!(
                elapsed < Duration::from_secs(10),
                "deadlock detection should fire promptly without waiting for 60s timer, took {elapsed:?}"
            );

            // Also verify Channel.recv() does NOT falsely deadlock while a timer task will send!
            {
                const SLOT_CH: usize = 0;

                unsafe extern "C" fn delayed_sender(
                    worker: *mut OSWorker,
                    _args: *const Value,
                    _argc: usize,
                    out: *mut Value,
                ) -> *mut OSWorker {
                    let w2 = unsafe { task_sleep_ns(worker, 25_000_000, false) };
                    let (ch_h, ch_p) = value_to_parts(unsafe { (&*w2).get_global(SLOT_CH) });
                    let (vh, vp) = value_to_parts(Value::int(42));
                    let st = unsafe { baml_rt_channel_try_send_fast(w2, ch_h, ch_p, vh, vp) };
                    assert_eq!(st, 0);
                    unsafe { *out = Value::NULL };
                    w2
                }

                unsafe extern "C" fn recv_root(
                    mut worker: *mut OSWorker,
                    _args: *const Value,
                    _argc: usize,
                    out: *mut Value,
                ) -> *mut OSWorker {
                    let mut ch = Value::NULL;
                    unsafe {
                        baml_rt_channel_new(
                            worker,
                            leaked_channel_class_raw(),
                            1,
                            0,
                            0,
                            &raw mut ch,
                        );
                        (&mut *worker).set_global(SLOT_CH, ch);
                    }
                    let (w2, _fut) = unsafe { spawn_rust(worker, delayed_sender, &[]) };
                    worker = w2;
                    let (w2, val) =
                        unsafe { task_channel_recv(worker, (&*worker).get_global(SLOT_CH), false) };
                    worker = w2;
                    let threw = unsafe { (*worker).0.ext.has_exception != 0 };
                    assert!(
                        !threw,
                        "channel recv must not falsely deadlock while timer peer is active"
                    );
                    unsafe { *out = val };
                    worker
                }

                let rt2 = Runtime::new(4, StackMaps::empty(), ptr::null());
                let mut worker2 = OSWorker::new(Arc::clone(&rt2));
                let sched2 = Scheduler::with_worker_count(Arc::clone(&rt2), 2);
                let res2 =
                    unsafe { sched2.run_rust_root_task(&mut worker2, recv_root, ptr::null(), 0) };
                sched2.detach();
                assert_eq!(res2.as_int(), Some(42));
            }
        }

        #[test]
        fn channel_sender_count_closes_channel_on_last_sender_drop() {
            const SLOT_CH: usize = 0;

            unsafe extern "C" fn receiver(
                worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let (w2, _) =
                    unsafe { task_channel_recv(worker, (&*worker).get_global(SLOT_CH), false) };
                let st = unsafe { baml_rt_channel_last_status(w2) };
                let saw_closed = st == i64::from(crate::CHANNEL_WAIT_CLOSED);
                unsafe {
                    *out = Value::int(i64::from(saw_closed));
                }
                w2
            }

            unsafe extern "C" fn root(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                let mut ch = Value::NULL;
                unsafe {
                    baml_rt_channel_new(worker, leaked_channel_class_raw(), 1, 0, 0, &raw mut ch);
                    (&mut *worker).set_global(SLOT_CH, ch);
                }
                let (ch_h, ch_p) = value_to_parts(ch);
                unsafe {
                    baml_rt_channel_sender_inc(ch_h, ch_p);
                    baml_rt_channel_sender_inc(ch_h, ch_p);
                }

                let (w2, recv_fut) = unsafe { spawn_rust(worker, receiver, &[]) };
                worker = w2;
                // Wait deterministically until `receiver` has enqueued itself on the empty channel.
                loop {
                    let ch_val = unsafe { (&*worker).get_global(SLOT_CH) };
                    let parked = unsafe { crate::borrow_channel_val(ch_val) }
                        .is_some_and(|inner| inner.recv_waiter_count() > 0);
                    if parked {
                        break;
                    }
                    worker = unsafe { task_yield(worker) };
                }

                // Dropping first of two senders must NOT close the channel.
                let (ch_h, ch_p) = value_to_parts(unsafe { (&*worker).get_global(SLOT_CH) });
                unsafe { baml_rt_channel_sender_dec(worker, ch_h, ch_p) };
                assert_eq!(
                    unsafe { baml_rt_channel_is_closed(ch_h, ch_p) },
                    0,
                    "channel must stay open while one sender remains"
                );

                // Dropping the last sender must close the channel and wake the receiver!
                unsafe { baml_rt_channel_sender_dec(worker, ch_h, ch_p) };
                assert_eq!(
                    unsafe { baml_rt_channel_is_closed(ch_h, ch_p) },
                    1,
                    "channel must close when last sender drops"
                );

                let (w2, saw_closed) = unsafe { task_await_future(worker, recv_fut, false) };
                worker = w2;
                unsafe { *out = saw_closed };
                worker
            }

            let rt = Runtime::new(4, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
            let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
            sched.detach();
            assert_eq!(
                res.as_int(),
                Some(1),
                "parked receiver must wake with ChannelClosed when last sender drops"
            );
        }

        #[test]
        fn global_spawn_during_static_init_queues_until_init_completes_and_survives_gc() {
            use std::ffi::c_void;

            use bex2_heap::read_string_str;

            static INIT_DONE: AtomicBool = AtomicBool::new(false);
            static NORMAL_CHILD_RAN: AtomicBool = AtomicBool::new(false);
            static BG_STARTED: AtomicBool = AtomicBool::new(false);
            static BG_SAW_INIT_DONE: AtomicBool = AtomicBool::new(false);

            unsafe extern "C" fn normal_child(
                worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                NORMAL_CHILD_RAN.store(true, Ordering::SeqCst);
                unsafe { *out = Value::int(11) };
                worker
            }

            unsafe extern "C" fn deferred_bg(
                worker: *mut OSWorker,
                args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                BG_STARTED.store(true, Ordering::SeqCst);
                BG_SAW_INIT_DONE.store(INIT_DONE.load(Ordering::SeqCst), Ordering::SeqCst);
                let w = unsafe { &*worker };
                let g0 = unsafe { read_string_str(w.get_global(0)) };
                let g1 = unsafe { read_string_str(w.get_global(1)) };
                let cap = unsafe { read_string_str(closure_capture(args, 0)) };
                assert_eq!(g0, Some("g0"));
                assert_eq!(g1, Some("g1"));
                assert_eq!(cap, Some("captured-payload"));
                unsafe { *out = Value::int(77) };
                worker
            }

            unsafe extern "C" fn init_with_global_spawn(worker_raw: *mut c_void) {
                let mut worker = worker_raw.cast::<OSWorker>();
                let g0 = unsafe { (&mut *worker).alloc_string_val("g0") };
                unsafe { (&mut *worker).set_global(0, g0) };

                // Spawn a `global_spawn` task capturing a heap string during `$init`.
                let cap = unsafe { (&mut *worker).alloc_string_val("captured-payload") };
                let bg_clo = alloc_rust_task_closure(unsafe { &mut *worker }, deferred_bg, &[cap]);
                let (bh, bp) = value_to_parts(bg_clo);
                let mut bg_fut = Value::NULL;
                unsafe { baml_rt_global_spawn_closure(worker, bh, bp, &raw mut bg_fut) };
                unsafe { (&mut *worker).set_global(2, bg_fut) };

                // Normal `spawn` MUST still execute immediately during `$init`.
                let normal_clo =
                    alloc_rust_task_closure(unsafe { &mut *worker }, normal_child, &[]);
                let (w1, normal_fut) = unsafe { task_spawn_simple(worker, normal_clo) };
                worker = w1;
                let (w2, normal_res) = unsafe { task_await_future(worker, normal_fut, false) };
                worker = w2;
                assert_eq!(normal_res.as_int(), Some(11));
                assert!(NORMAL_CHILD_RAN.load(Ordering::SeqCst));

                // Sleep, yield, and trigger STW GC while `$init` is still running:
                // the deferred `global_spawn` task MUST NOT run yet, and its closure
                // + captures must stay GC-rooted!
                worker = unsafe { task_sleep_ns(worker, 15_000_000, false) };
                for _ in 0..4 {
                    worker = unsafe { task_yield(worker) };
                }
                for _ in 0..3 {
                    unsafe { (&mut *worker).collect(0) };
                }

                let sched = Scheduler::from_worker(unsafe { &*worker }).unwrap();
                assert!(sched.is_static_init_in_progress());
                assert_eq!(sched.live_global_tasks(), 0);
                assert!(
                    !BG_STARTED.load(Ordering::SeqCst),
                    "global_spawn task must not start while $init is in progress"
                );

                // Initialize late global AFTER yielding/sleeping, right before `$init` exits.
                let g1 = unsafe { (&mut *worker).alloc_string_val("g1") };
                unsafe { (&mut *worker).set_global(1, g1) };
                INIT_DONE.store(true, Ordering::SeqCst);
            }

            unsafe extern "C" fn main_after_init(
                worker_raw: *mut c_void,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
                _type_args: *const Value,
                _type_arg_count: usize,
            ) {
                let worker = worker_raw.cast::<OSWorker>();
                let bg_fut = unsafe { (&*worker).get_global(2) };
                let (_w2, res) = unsafe { task_await_future(worker, bg_fut, false) };
                unsafe { *out = res };
            }

            INIT_DONE.store(false, Ordering::SeqCst);
            NORMAL_CHILD_RAN.store(false, Ordering::SeqCst);
            BG_STARTED.store(false, Ordering::SeqCst);
            BG_SAW_INIT_DONE.store(false, Ordering::SeqCst);

            let rt = Runtime::new(4, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 4);
            let res = unsafe {
                sched.run_root_task_with_init(
                    &mut worker,
                    Some(init_with_global_spawn),
                    main_after_init,
                    ptr::null(),
                    0,
                )
            };
            let live = sched.live_global_tasks();
            let in_progress = sched.is_static_init_in_progress();
            let done = sched.pkg_init.is_static_init_done();
            sched.detach();

            assert!(!worker.has_exception());
            assert_eq!(res.as_int(), Some(77));
            assert!(BG_STARTED.load(Ordering::SeqCst));
            assert!(
                BG_SAW_INIT_DONE.load(Ordering::SeqCst),
                "deferred global_spawn task must run only after $init finishes"
            );
            assert_eq!(live, 0);
            assert!(!in_progress);
            assert!(done);
        }

        #[test]
        fn global_spawn_during_in_task_program_init_starts_immediately_after_init() {
            use std::ffi::c_void;

            use bex2_heap::read_string_str;

            static INIT_DONE: AtomicBool = AtomicBool::new(false);
            static BG_STARTED: AtomicBool = AtomicBool::new(false);

            unsafe extern "C" fn deferred_bg(
                worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                assert!(
                    INIT_DONE.load(Ordering::SeqCst),
                    "deferred global_spawn must not observe INIT_DONE == false"
                );
                BG_STARTED.store(true, Ordering::SeqCst);
                let late = unsafe { read_string_str((&*worker).get_global(0)) };
                assert_eq!(late, Some("late-global"));
                unsafe { *out = Value::int(99) };
                worker
            }

            unsafe extern "C" fn my_init(worker_raw: *mut c_void) {
                let mut worker = worker_raw.cast::<OSWorker>();
                let clo = alloc_rust_task_closure(unsafe { &mut *worker }, deferred_bg, &[]);
                let (h, p) = value_to_parts(clo);
                let mut fut = Value::NULL;
                unsafe { baml_rt_global_spawn_closure(worker, h, p, &raw mut fut) };
                unsafe { (&mut *worker).set_global(1, fut) };

                // Sleep and yield across workers: deferred task must still wait.
                worker = unsafe { task_sleep_ns(worker, 15_000_000, false) };
                worker = unsafe { task_yield(worker) };
                assert!(
                    !BG_STARTED.load(Ordering::SeqCst),
                    "global_spawn must stay queued until task_program_init_once finishes"
                );

                let late = unsafe { (&mut *worker).alloc_string_val("late-global") };
                unsafe { (&mut *worker).set_global(0, late) };
                INIT_DONE.store(true, Ordering::SeqCst);
            }

            unsafe extern "C" fn root(
                mut worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                worker = unsafe { task_program_init_once(worker, my_init) };
                assert!(!unsafe { (*worker).has_exception() });
                // Immediately await the deferred task's future: it must already be
                // enqueued and run now that `$init` has finished!
                let fut = unsafe { (&*worker).get_global(1) };
                let (w2, res) = unsafe { task_await_future(worker, fut, false) };
                worker = w2;
                unsafe { *out = res };
                worker
            }

            INIT_DONE.store(false, Ordering::SeqCst);
            BG_STARTED.store(false, Ordering::SeqCst);

            let rt = Runtime::new(4, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 4);
            let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
            let live = sched.live_global_tasks();
            let in_progress = sched.is_static_init_in_progress();
            sched.detach();

            assert!(!worker.has_exception());
            assert_eq!(res.as_int(), Some(99));
            assert!(BG_STARTED.load(Ordering::SeqCst));
            assert_eq!(live, 0);
            assert!(!in_progress);
        }

        #[test]
        fn global_spawn_during_failing_static_init_is_cancelled_without_hanging() {
            use std::ffi::c_void;

            use bex2_heap_types::FUTURE_CANCELLED;

            static BG_STARTED: AtomicBool = AtomicBool::new(false);

            unsafe extern "C" fn never_run_bg(
                worker: *mut OSWorker,
                _args: *const Value,
                _argc: usize,
                out: *mut Value,
            ) -> *mut OSWorker {
                BG_STARTED.store(true, Ordering::SeqCst);
                unsafe { *out = Value::int(1) };
                worker
            }

            unsafe extern "C" fn failing_init(worker_raw: *mut c_void) {
                let mut worker = worker_raw.cast::<OSWorker>();
                let clo = alloc_rust_task_closure(unsafe { &mut *worker }, never_run_bg, &[]);
                let (h, p) = value_to_parts(clo);
                let mut fut = Value::NULL;
                unsafe { baml_rt_global_spawn_closure(worker, h, p, &raw mut fut) };
                unsafe { (&mut *worker).set_global(0, fut) };

                worker = unsafe { task_sleep_ns(worker, 10_000_000, false) };
                assert!(!BG_STARTED.load(Ordering::SeqCst));
                unsafe {
                    (*worker).throw_panic(bex2_abi::RtPanic::UserPanic("init_failed"));
                }
            }

            BG_STARTED.store(false, Ordering::SeqCst);

            let rt = Runtime::new(2, StackMaps::empty(), ptr::null());
            let mut worker = OSWorker::new(Arc::clone(&rt));
            let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
            unsafe { sched.run_program_init_once(&mut worker, failing_init) };

            assert!(worker.has_exception());
            let _ = worker.take_exception();
            assert!(
                !BG_STARTED.load(Ordering::SeqCst),
                "deferred global_spawn task must never run when $init fails"
            );
            assert!(!sched.is_static_init_in_progress());
            assert_eq!(
                sched.live_global_tasks(),
                0,
                "failed $init must not leave live_global_tasks > 0"
            );
            let fut = worker.get_global(0);
            let fut_ptr = value_as_future(fut).expect("global 0 must hold deferred FutureObject");
            assert_eq!(unsafe { future_status(fut_ptr) }, FUTURE_CANCELLED);

            sched.detach();
        }
    }
}
