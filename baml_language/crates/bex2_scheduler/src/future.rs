//! Lock-free [`FutureObject`] settlement, single-word Treiber waiter stacks in
//! [`FutureObject::state`], pooled refcounted [`WaiterNode`]s (`refs = 2`), and
//! [`AwaitAnyGroup`] coordination.

use std::{
    mem::{align_of, size_of},
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering},
    },
};

use bex2_abi::{FUTURE_PENDING, object_to_value, value_layout};
use bex2_heap::Heap;
use bex2_heap_types::{
    FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_READY, FUTURE_SETTLED, FutureFlags, FutureObject,
    ObjectLayout, Value,
};

use crate::task::BexTask;

/// `WaiterNode::kind` for a single-future `await`.
pub const WAITER_KIND_SINGLE: u32 = 0;

/// `WaiterNode::kind` for an `AwaitAny` registration linked to an [`AwaitAnyGroup`].
pub const WAITER_KIND_AWAIT_ANY: u32 = 1;

/// Pooled refcounted waiter node (32 bytes, 8-byte aligned) registered on
/// [`FutureObject::state`].
///
/// Alignment `>= 8` guarantees the low two bits of every `*mut WaiterNode` are
/// `00`, so `(state & FUTURE_SETTLED) == 0` unambiguously distinguishes pending
/// waiter-stack heads from terminal states (`1`, `2`, `3`).
///
/// Always initialized with `refs = 2`:
/// - Ref 1 is owned by the [`FutureObject`]'s Treiber stack (released on settlement).
/// - Ref 2 is owned by the waiting [`BexTask`] / [`AwaitAnyGroup`] (released on wakeup/cancel).
#[repr(C, align(8))]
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
const _: () = assert!(align_of::<WaiterNode>() >= 8);

unsafe impl Send for WaiterNode {}
unsafe impl Sync for WaiterNode {}

/// Shared coordination record for an active `Terminator::AwaitAny` suspension.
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

        debug_assert_eq!(
            (node as usize as u64) & FUTURE_SETTLED,
            0,
            "WaiterNode must have low 2 bits clear"
        );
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
// Lock-Free Single-Word FutureObject Operations
// ============================================================================

/// Returns the settlement status (`FUTURE_PENDING`, `FUTURE_READY`,
/// `FUTURE_ERROR`, or `FUTURE_CANCELLED`) with `SeqCst` ordering so post-`TASK_PARKING`
/// Dekker checks on ARM64 cannot reorder before the `TASK_PARKING` store.
#[inline]
pub unsafe fn future_status(future: *const FutureObject) -> u64 {
    let raw = unsafe { (*future).state.load(Ordering::SeqCst) };
    if (raw & FUTURE_SETTLED) == 0 {
        FUTURE_PENDING
    } else {
        raw
    }
}

/// Marks a settled [`FutureObject`] as observed (`FutureFlags::OBSERVED`).
#[inline]
pub unsafe fn future_mark_observed(future: *const FutureObject) {
    unsafe {
        (*future)
            .flags
            .fetch_or(FutureFlags::OBSERVED.bits(), Ordering::AcqRel);
    }
}

/// Bit 1 of [`FutureObject::flags`]: claimed atomically by the winning settler
/// before writing `value` and `trace`, preventing racing settlers from clobbering
/// an already-settled future's payload.
const FUTURE_FLAG_SETTLING: u64 = FutureFlags::SETTLING.bits();

/// Reads `(status, value, context)` from a settled [`FutureObject`].
///
/// # Safety
/// Must only be called after observing `future_status(future) != FUTURE_PENDING`
/// (with `Acquire`/`SeqCst` ordering), which synchronizes with the sole settler's
/// `value` and `trace` writes.
#[inline]
pub unsafe fn future_read_settled(future: *const FutureObject) -> (u64, Value, Value) {
    let status = unsafe { future_status(future) };
    let val = unsafe { (*future).value.get_relaxed() };
    let ctx = match unsafe { (*future).trace } {
        Some(obj) => unsafe { object_to_value(obj) },
        None => Value::NULL,
    };
    (status, val, ctx)
}

/// Attempts to push `node` onto `future.state`'s single-word Treiber waiter stack.
///
/// Returns `Ok(())` if registered while `future` was still pending, or `Err(())`
/// if `future` already settled (`(state & FUTURE_SETTLED) != 0`), in which case
/// `future` did NOT take ownership of `node`'s future-side reference.
#[allow(clippy::result_unit_err)]
pub unsafe fn future_try_push_waiter(
    future: *const FutureObject,
    node: *mut WaiterNode,
) -> Result<(), ()> {
    let node_u64 = node as usize as u64;
    debug_assert_eq!(node_u64 & FUTURE_SETTLED, 0);
    let state = unsafe { &(*future).state };
    let mut head = state.load(Ordering::SeqCst);
    loop {
        if (head & FUTURE_SETTLED) != 0 {
            return Err(());
        }
        #[allow(clippy::cast_possible_truncation)]
        unsafe {
            (*node).next.store(head as usize, Ordering::Relaxed);
        }
        match state.compare_exchange_weak(head, node_u64, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Ok(()),
            Err(observed) => head = observed,
        }
    }
}

/// Atomically settles `future` (`pending/waiter_head -> new_status`), publishes
/// `(value, context)` with publication-safe 128-bit stores, detaches `task`,
/// and invokes `wake_fn(task, gen)` for every waiter popped from the Treiber
/// stack before releasing the future's reference on each [`WaiterNode`].
///
/// Returns `true` if this call performed the settlement transition, `false` if
/// `future` was already settled.
pub unsafe fn future_settle(
    heap: &Heap,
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

    // Claim exclusive single-writer settlement FIRST so racing settlers (e.g.
    // `fut.cancel()` racing with normal completion) never clobber `value` or `trace`.
    let prev_flags = unsafe {
        (*future)
            .flags
            .fetch_or(FUTURE_FLAG_SETTLING, Ordering::AcqRel)
    };
    if (prev_flags & FUTURE_FLAG_SETTLING) != 0 {
        return false;
    }

    // Sole writer of `value` and `trace`: publish both BEFORE transitioning `state`
    // (readers SeqCst/Acquire-load `state`) and dirty `future`'s cards for the
    // generational write barrier.
    unsafe {
        (*future).value.store_pub_unbarriered(value);
        (*future).trace = context.as_ptr();
        if value.is_object() || context.is_object() {
            heap.dirty_card_range(future as usize, size_of::<FutureObject>());
        }
    }

    // Single compare_exchange loop atomically transitions pending/waiters -> `new_status`
    // and claims the entire Treiber waiter list.
    let state = unsafe { &(*future).state };
    let mut head = state.load(Ordering::SeqCst);
    let waiter_head = loop {
        debug_assert!(
            (head & FUTURE_SETTLED) == 0,
            "sole FUTURE_FLAG_SETTLING owner observed already-settled state"
        );
        match state.compare_exchange_weak(head, new_status, Ordering::SeqCst, Ordering::SeqCst) {
            #[allow(clippy::cast_possible_truncation)]
            Ok(_) => break head as usize,
            Err(observed) => head = observed,
        }
    };

    // Detach task handle now that the future is terminal.
    unsafe { (*future).task.store(ptr::null_mut(), Ordering::Release) };

    let mut cur = waiter_head;
    while cur != 0 {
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

/// Returns a null-checked `*mut FutureObject` if `val` points to a [`FutureObject`].
#[inline]
pub fn value_as_future(val: Value) -> Option<*mut FutureObject> {
    if unsafe { value_layout(val) } == Some(ObjectLayout::Future) {
        val.as_ptr()
            .map(|p| p.addr().as_ptr().cast::<FutureObject>())
    } else {
        None
    }
}

static NEXT_FUTURE_IDENTITY_ID: AtomicU32 = AtomicU32::new(1);

/// Returns (or atomically assigns) a permanent, settlement-invariant and
/// GC-relocation-invariant non-zero identity ID stored in [`FutureObject::identity_id`].
#[inline]
pub unsafe fn future_identity_id(fut: *mut FutureObject) -> u32 {
    let atom = unsafe { &(*fut).identity_id };
    let existing = atom.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let fresh = loop {
        let n = NEXT_FUTURE_IDENTITY_ID.fetch_add(1, Ordering::Relaxed);
        if n != 0 {
            break n;
        }
    };
    match atom.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(observed) => observed,
    }
}

const _: () = assert!(ptr::null::<WaiterNode>().is_null());
