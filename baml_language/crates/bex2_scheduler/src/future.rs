//! Lock-free [`FutureObject`] settlement, Treiber waiter stacks, pooled
//! refcounted [`WaiterNode`]s (`refs = 2`), and [`AwaitAnyGroup`] coordination.

use std::{
    mem::size_of,
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering},
    },
};

use bex2_heap_types::{
    layout::{
        FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_OBSERVED_BIT, FUTURE_PENDING, FUTURE_READY,
        FUTURE_STATE_MASK, FUTURE_WAITERS_CLOSED,
    },
    object::FutureObject,
    value::{
        HEADER_PAYLOAD_MASK, ObjectHeader, Value, atomic_load_value_relaxed, atomic_store_value_pub,
    },
};

use crate::task::BexTask;

/// `WaiterNode::kind` for a single-future `await`.
pub const WAITER_KIND_SINGLE: u32 = 0;

/// `WaiterNode::kind` for an `AwaitAny` registration linked to an [`AwaitAnyGroup`].
pub const WAITER_KIND_AWAIT_ANY: u32 = 1;

/// Pooled refcounted waiter node (32 bytes) registered on [`FutureObject::waiters`].
///
/// Always initialized with `refs = 2`:
/// - Ref 1 is owned by the [`FutureObject`]'s Treiber stack (released on settlement).
/// - Ref 2 is owned by the waiting [`BexTask`] / [`AwaitAnyGroup`] (released on wakeup/cancel).
///
/// This completely eliminates use-after-free when a waiting task wakes early
/// from `AwaitAny` or cancellation while a loser `FutureObject` still holds the node.
#[repr(C)]
pub struct WaiterNode {
    /// Intrusive Treiber stack next pointer (or `0` at end).
    pub next: AtomicUsize,
    /// Reference count (`2` on acquisition; returned to [`WaiterPool`] when it reaches `0`).
    pub refs: AtomicU32,
    /// [`WAITER_KIND_SINGLE`] or [`WAITER_KIND_AWAIT_ANY`].
    pub kind: u32,
    /// `*mut BexTask` (`WAITER_KIND_SINGLE`) or `*mut AwaitAnyGroup` (`WAITER_KIND_AWAIT_ANY`).
    pub target: usize,
    /// Task generation (`WAITER_KIND_SINGLE`) or future array index (`WAITER_KIND_AWAIT_ANY`).
    pub index_or_gen: u64,
}

const _: () = assert!(size_of::<WaiterNode>() == 32);

unsafe impl Send for WaiterNode {}
unsafe impl Sync for WaiterNode {}

/// Shared coordination record for an active `Terminator::AwaitAny` suspension.
///
/// Reference-counted so unsettled loser [`WaiterNode`]s can safely drop their
/// reference after the awaiting [`BexTask`] has already resumed.
pub struct AwaitAnyGroup {
    /// Winning index into the input `futures` array (`-1` until first future settles).
    pub winner: AtomicI64,
    /// Waiting [`BexTask`] pointer.
    pub task: *mut BexTask,
    /// Expected [`BexTask::generation`] to guard against recycled-slot ABA.
    pub task_gen: u32,
    /// Reference count: `1` owned by the awaiting `BexTask` + `1` per registered `WaiterNode`.
    pub refs: AtomicU32,
}

unsafe impl Send for AwaitAnyGroup {}
unsafe impl Sync for AwaitAnyGroup {}

impl AwaitAnyGroup {
    /// Allocates a new `AwaitAnyGroup` with initial `refs = 1` (owned by the awaiting task).
    pub fn allocate(task: *mut BexTask, task_gen: u32) -> *mut Self {
        Box::into_raw(Box::new(Self {
            winner: AtomicI64::new(-1),
            task,
            task_gen,
            refs: AtomicU32::new(1),
        }))
    }

    /// Increments the reference count for an additional [`WaiterNode`] pointing here.
    #[inline]
    pub fn add_ref(&self) {
        self.refs.fetch_add(1, Ordering::Relaxed);
    }

    /// Attempts to claim the winning index (`-1 -> idx`). Returns `true` iff this
    /// call was the first settlement to win the race.
    #[inline]
    pub fn try_win(&self, idx: i64) -> bool {
        self.winner
            .compare_exchange(-1, idx, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Loads the winning index (`>= 0`) if any future has settled, or `None`.
    #[inline]
    pub fn winner(&self) -> Option<i64> {
        let w = self.winner.load(Ordering::SeqCst);
        if w >= 0 { Some(w) } else { None }
    }

    /// Releases one reference and frees the `AwaitAnyGroup` when `refs` hits `0`.
    ///
    /// # Safety
    /// `group` must be a valid pointer previously returned by [`Self::allocate`].
    #[inline]
    pub unsafe fn release(group: *mut Self) {
        if group.is_null() {
            return;
        }
        let prev = unsafe { (*group).refs.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            unsafe { drop(Box::from_raw(group)) };
        }
    }
}

/// Chunked non-moving pool of 32-byte [`WaiterNode`]s with bounded reuse.
const WAITERS_PER_SLAB: usize = 512;

struct WaiterPoolState {
    slabs: Vec<Box<[WaiterNode; WAITERS_PER_SLAB]>>,
    free_list: Vec<*mut WaiterNode>,
}

unsafe impl Send for WaiterPoolState {}

pub struct WaiterPool {
    inner: Mutex<WaiterPoolState>,
}

unsafe impl Send for WaiterPool {}
unsafe impl Sync for WaiterPool {}

impl WaiterPool {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(WaiterPoolState {
                slabs: Vec::new(),
                free_list: Vec::new(),
            }),
        }
    }

    /// Acquires a [`WaiterNode`] initialized with `refs = 2`.
    pub fn acquire(&self, kind: u32, target: usize, index_or_gen: u64) -> *mut WaiterNode {
        let mut guard = self.inner.lock().unwrap();
        let node = match guard.free_list.pop() {
            Some(ptr) => ptr,
            None => {
                let mut slab: Box<[WaiterNode; WAITERS_PER_SLAB]> =
                    Box::new(std::array::from_fn(|_| WaiterNode {
                        next: AtomicUsize::new(0),
                        refs: AtomicU32::new(0),
                        kind: 0,
                        target: 0,
                        index_or_gen: 0,
                    }));
                for i in (1..WAITERS_PER_SLAB).rev() {
                    guard.free_list.push(&raw mut slab[i]);
                }
                let first = &raw mut slab[0];
                guard.slabs.push(slab);
                first
            }
        };
        drop(guard);

        unsafe {
            (*node).next.store(0, Ordering::Relaxed);
            (*node).refs.store(2, Ordering::Release);
            (*node).kind = kind;
            (*node).target = target;
            (*node).index_or_gen = index_or_gen;
        }
        node
    }

    /// Decrements `node.refs`; when it transitions `1 -> 0`, releases any linked
    /// [`AwaitAnyGroup`] ref and returns `node` to the pool.
    ///
    /// # Safety
    /// `node` must be a valid pointer acquired from this [`WaiterPool`].
    pub unsafe fn release(&self, node: *mut WaiterNode) {
        if node.is_null() {
            return;
        }
        let prev = unsafe { (*node).refs.fetch_sub(1, Ordering::AcqRel) };
        debug_assert!(prev >= 1, "WaiterNode double-release");
        if prev == 1 {
            let kind = unsafe { (*node).kind };
            let target = unsafe { (*node).target };
            if kind == WAITER_KIND_AWAIT_ANY && target != 0 {
                unsafe { AwaitAnyGroup::release(target as *mut AwaitAnyGroup) };
            }
            unsafe {
                (*node).next.store(0, Ordering::Relaxed);
                (*node).target = 0;
                (*node).index_or_gen = 0;
            }
            self.inner.lock().unwrap().free_list.push(node);
        }
    }
}

impl Default for WaiterPool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Lock-Free FutureObject Operations
// ============================================================================

/// Returns the 2-bit settlement status (`FUTURE_PENDING`, `FUTURE_READY`,
/// `FUTURE_ERROR`, or `FUTURE_CANCELLED`) with `SeqCst` ordering so post-`TASK_PARKING`
/// Dekker checks on ARM64 cannot reorder before the `TASK_PARKING` store.
#[inline]
pub unsafe fn future_status(future: *const FutureObject) -> u64 {
    unsafe { (*future).state.load(Ordering::SeqCst) & FUTURE_STATE_MASK }
}

/// Marks a settled [`FutureObject`] as observed (`FUTURE_OBSERVED_BIT`).
#[inline]
pub unsafe fn future_mark_observed(future: *const FutureObject) {
    unsafe {
        (*future)
            .state
            .fetch_or(FUTURE_OBSERVED_BIT, Ordering::AcqRel);
    }
}

/// Reads `(status, value, context)` from a settled [`FutureObject`].
#[inline]
pub unsafe fn future_read_settled(future: *const FutureObject) -> (u64, Value, Value) {
    let status = unsafe { future_status(future) };
    let val = unsafe { atomic_load_value_relaxed(&raw const (*future).value) };
    let ctx = unsafe { atomic_load_value_relaxed(&raw const (*future).context) };
    (status, val, ctx)
}

/// Attempts to push `node` onto `future.waiters` Treiber stack.
///
/// Returns `Ok(())` if registered while `future` was still pending, or `Err(())`
/// if `future` already settled (`FUTURE_WAITERS_CLOSED`), in which case `future`
/// did NOT take ownership of `node`'s future-side reference.
#[allow(clippy::result_unit_err)]
pub unsafe fn future_try_push_waiter(
    future: *const FutureObject,
    node: *mut WaiterNode,
) -> Result<(), ()> {
    let waiters = unsafe { &(*future).waiters };
    let mut head = waiters.load(Ordering::SeqCst);
    loop {
        if head == FUTURE_WAITERS_CLOSED {
            return Err(());
        }
        unsafe { (*node).next.store(head, Ordering::Relaxed) };
        match waiters.compare_exchange_weak(head, node as usize, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => return Ok(()),
            Err(observed) => head = observed,
        }
    }
}

/// Atomically settles `future` (`FUTURE_PENDING -> new_status`), publishes
/// `(value, context)` with publication-safe 128-bit stores, closes the Treiber
/// waiter stack, clears `task_ptr`, and invokes `wake_fn(task, gen)` for every
/// waiter before releasing the future's reference on each [`WaiterNode`].
///
/// Returns `true` if this call performed the settlement transition, `false` if
/// `future` was already settled.
pub unsafe fn future_settle(
    future: *mut FutureObject,
    new_status: u64,
    value: Value,
    context: Value,
    waiter_pool: &WaiterPool,
    mut wake_fn: impl FnMut(*mut BexTask, u32),
) -> bool {
    debug_assert!(
        matches!(new_status, FUTURE_READY | FUTURE_ERROR | FUTURE_CANCELLED),
        "invalid terminal future status {new_status}"
    );

    // Publish value and context BEFORE transitioning state (readers Acquire-load `state`).
    unsafe {
        atomic_store_value_pub(&raw mut (*future).value, value);
        atomic_store_value_pub(&raw mut (*future).context, context);
    }

    // Only one settler can transition `FUTURE_PENDING -> new_status`.
    let won = unsafe {
        (*future)
            .state
            .compare_exchange(
                FUTURE_PENDING,
                new_status,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
    };
    if !won {
        return false;
    }

    // Detach task handle now that the future is terminal.
    unsafe { (*future).task_ptr.store(0, Ordering::Release) };

    // Atomically swap Treiber head to `FUTURE_WAITERS_CLOSED` and drain all waiters.
    let mut cur = unsafe {
        (*future)
            .waiters
            .swap(FUTURE_WAITERS_CLOSED, Ordering::SeqCst)
    };
    while cur != 0 && cur != FUTURE_WAITERS_CLOSED {
        let node = cur as *mut WaiterNode;
        // Read `next`, `kind`, `target`, `index_or_gen` BEFORE releasing our ref!
        let next = unsafe { (*node).next.load(Ordering::Relaxed) };
        let kind = unsafe { (*node).kind };
        let target = unsafe { (*node).target };
        let index_or_gen = unsafe { (*node).index_or_gen };

        match kind {
            WAITER_KIND_SINGLE if target != 0 => {
                #[allow(clippy::cast_possible_truncation)]
                wake_fn(target as *mut BexTask, index_or_gen as u32);
            }
            WAITER_KIND_AWAIT_ANY if target != 0 => {
                let group = target as *const AwaitAnyGroup;
                #[allow(clippy::cast_possible_wrap)]
                if unsafe { (*group).try_win(index_or_gen as i64) } {
                    let task = unsafe { (*group).task };
                    let task_gen = unsafe { (*group).task_gen };
                    wake_fn(task, task_gen);
                }
            }
            _ => {}
        }

        // Release the FutureObject's reference on `node`.
        unsafe { waiter_pool.release(node) };
        cur = next;
    }

    true
}

/// Drops a `WaiterNode` twice (for the case where `future_try_push_waiter` returned `Err`
/// because the future had already settled before taking ownership).
#[inline]
pub unsafe fn discard_unregistered_waiter(waiter_pool: &WaiterPool, node: *mut WaiterNode) {
    unsafe {
        waiter_pool.release(node);
        waiter_pool.release(node);
    }
}

/// Returns a null-checked `*mut FutureObject` if `val` has `tag::FUTURE`.
#[inline]
pub fn value_as_future(val: Value) -> Option<*mut FutureObject> {
    if val.type_id() == bex2_heap_types::value::tag::FUTURE && !val.as_ptr_unchecked().is_null() {
        Some(val.as_ptr_unchecked().cast::<FutureObject>())
    } else {
        None
    }
}

static NEXT_FUTURE_IDENTITY_ID: AtomicU32 = AtomicU32::new(1);

/// Returns (or atomically assigns) a permanent, settlement-invariant and
/// GC-relocation-invariant non-zero 27-bit identity ID stored in bits `32..58`
/// of [`FutureObject::header`].
///
/// Safe across Cheney copying GC because `collector.rs` copies `ObjectHeader`
/// verbatim and validates only the tag bits (`0..16`).
#[inline]
pub unsafe fn future_identity_id(fut: *mut FutureObject) -> u32 {
    let hdr_atom = unsafe { &*(&raw const (*fut).header).cast::<AtomicUsize>() };
    loop {
        let raw = hdr_atom.load(Ordering::Acquire);
        let hdr = ObjectHeader(raw);
        let existing = hdr.payload_27();
        if existing != 0 {
            return existing;
        }
        #[allow(clippy::cast_possible_truncation)]
        let mask = HEADER_PAYLOAD_MASK as u32;
        let fresh = loop {
            let n = NEXT_FUTURE_IDENTITY_ID.fetch_add(1, Ordering::Relaxed) & mask;
            if n != 0 {
                break n;
            }
        };
        let updated = hdr.set_payload_27(fresh).0;
        if hdr_atom
            .compare_exchange_weak(raw, updated, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return fresh;
        }
    }
}

const _: () = assert!(ptr::null::<WaiterNode>().is_null());
