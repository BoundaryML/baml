//! Settling [`FutureObject`]s and waiting for them.
//!
//! While a future is pending, [`FutureObject::state`] is the head of a doubly
//! linked list of [`WaiterNode`]s, with `LOCKED` set while someone changes the
//! list or settles the future. Once it settles, the state is the final status.
//!
//! A waiter owns its node and unlinks it when its wait ends, so a future never
//! refers to a wait that is over.
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicI64, AtomicU64, Ordering},
};

use bex2_abi::{FUTURE_PENDING, object_to_value, value_layout};
use bex2_heap::Heap;
use bex2_heap_types::{
    FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_READY, FUTURE_SETTLED, FutureFlags, FutureObject,
    ObjectLayout, Value,
};

use crate::task::BexTask;

pub type FutureCallbackFn = unsafe extern "C" fn(ctx: *mut c_void);

/// What settling a future does for one waiter.
#[derive(Clone, Copy)]
pub enum WaiterTarget {
    /// Wakes `task`. A wait for the first of several futures also gives where to
    /// record the winner (`-1` until there is one) and this future's index; only
    /// the winner wakes the task.
    Task {
        task: *mut BexTask,
        generation: u32,
        first_of: Option<(*const AtomicI64, i64)>,
    },
    /// Runs `run(ctx)`. The future owns the node, which is boxed.
    Callback {
        run: FutureCallbackFn,
        ctx: *mut c_void,
    },
}

/// One wait for one future. It must not move while it is linked.
#[repr(align(8))]
pub struct WaiterNode {
    next: *mut WaiterNode,
    prev: *mut WaiterNode,
    linked: bool,
    pub(crate) target: WaiterTarget,
    /// The future waited for, or null for a callback. The collector updates it,
    /// so that the waiter can find a future that moved.
    pub(crate) future: Value,
    /// Every access to the node also goes through this, for loom to check.
    #[cfg(baml_loom)]
    pub race: loom::cell::UnsafeCell<()>,
}

// The low bits of a node's address are free for the lock and the final states.
const _: () = assert!(align_of::<WaiterNode>() as u64 > LOCKED | FUTURE_SETTLED);

// SAFETY: A linked node is accessed only under its future's lock bit, and an
// unlinked one only by its owner.
unsafe impl Send for WaiterNode {}

impl WaiterNode {
    pub fn new(future: Value, target: WaiterTarget) -> Self {
        Self {
            next: ptr::null_mut(),
            prev: ptr::null_mut(),
            linked: false,
            target,
            future,
            #[cfg(baml_loom)]
            race: loom::cell::UnsafeCell::new(()),
        }
    }

    /// A node that waits for nothing.
    pub fn idle() -> Self {
        Self::new(
            Value::NULL,
            WaiterTarget::Task {
                task: ptr::null_mut(),
                generation: 0,
                first_of: None,
            },
        )
    }
}

/// Bit 2 of a pending [`FutureObject::state`]: someone is using the waiter list.
///
/// Held for a few instructions, and never across a safepoint, so a collection
/// never sees it.
const LOCKED: u64 = 1 << 2;

/// The state word of a future, or loom's stand-in for it.
///
/// `SeqCst` throughout: a waiter stores `TASK_PARKING` and then reads this word,
/// while a settler writes this word and then reads the task's state.
pub trait StateWord {
    fn get(&self) -> u64;
    fn replace(&self, old: u64, new: u64) -> bool;
    fn set(&self, state: u64);
    fn wait(&self, spins: u32);
}

impl StateWord for AtomicU64 {
    #[inline]
    fn get(&self) -> u64 {
        self.load(Ordering::SeqCst)
    }
    #[inline]
    fn replace(&self, old: u64, new: u64) -> bool {
        self.compare_exchange_weak(old, new, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    #[inline]
    fn set(&self, state: u64) {
        self.store(state, Ordering::SeqCst);
    }
    fn wait(&self, spins: u32) {
        if spins.is_multiple_of(64) {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
}

/// Locks the waiter list of a pending future and returns its first node, or
/// `None` once the future has settled.
#[inline]
fn lock(state: &impl StateWord) -> Option<*mut WaiterNode> {
    let mut spins = 0;
    loop {
        let cur = state.get();
        if cur & FUTURE_SETTLED != 0 {
            return None;
        }
        if cur & LOCKED == 0 && state.replace(cur, cur | LOCKED) {
            #[allow(clippy::cast_possible_truncation)]
            return Some(ptr::with_exposed_provenance_mut(cur as usize));
        }
        spins += 1;
        state.wait(spins);
    }
}

#[inline]
fn unlock(state: &impl StateWord, head: *mut WaiterNode) {
    state.set(head.expose_provenance() as u64);
}
/// Links `node`, unless it already is. Returns `false` if the future has
/// settled, and then `node` is not linked.
///
/// # Safety
/// `node` must stay valid and in place until the future settles or
/// [`unlink_waiter`] returns.
pub unsafe fn link_waiter(state: &impl StateWord, node: *mut WaiterNode) -> bool {
    let Some(head) = lock(state) else {
        return false;
    };
    // SAFETY: The lock gives access to `node` and to every linked node.
    unsafe {
        #[cfg(baml_loom)]
        (*node).race.with_mut(|_| ());
        if (*node).linked {
            unlock(state, head);
            return true;
        }
        (*node).linked = true;
        (*node).prev = ptr::null_mut();
        (*node).next = head;
        if !head.is_null() {
            (*head).prev = node;
        }
    }
    unlock(state, node);
    true
}

/// Ends the wait of `node`: nothing touches it after this. Returns `false` if
/// the future has settled.
///
/// Whether `node` is linked is itself only known under the lock, or once the
/// final state is seen.
///
/// # Safety
/// `node` must be valid, and used with no other future since it was made.
pub unsafe fn unlink_waiter(state: &impl StateWord, node: *mut WaiterNode) -> bool {
    let Some(mut head) = lock(state) else {
        return false;
    };
    // SAFETY: The lock gives access to `node` and to every linked node.
    unsafe {
        #[cfg(baml_loom)]
        (*node).race.with_mut(|_| ());
        let WaiterNode { next, prev, .. } = *node;
        if std::mem::replace(&mut (*node).linked, false) {
            if prev.is_null() {
                head = next;
            } else {
                (*prev).next = next;
            }
            if !next.is_null() {
                (*next).prev = prev;
            }
        }
    }
    unlock(state, head);
    true
}

/// Settles a future with `status`, once: runs `publish` to write its result,
/// then stores the state, then wakes every waiter. Returns `false` if it had
/// already settled.
///
/// # Safety
/// Every linked node must be valid. `publish` and `wake` must not reach a safepoint.
pub unsafe fn settle_waiters(
    state: &impl StateWord,
    status: u64,
    publish: impl FnOnce(),
    mut wake: impl FnMut(*mut BexTask, u32),
) -> bool {
    let Some(mut node) = lock(state) else {
        return false;
    };
    publish();
    // The nodes belong to their waiters again once the state is stored, so take
    // what is needed from them first. Most futures have one waiter.
    let mut first = None;
    let mut rest = Vec::new();
    while !node.is_null() {
        // SAFETY: The lock gives access to every linked node.
        let (next, target) = unsafe {
            #[cfg(baml_loom)]
            (*node).race.with_mut(|_| ());
            (*node).linked = false;
            ((*node).next, (*node).target)
        };
        let run = match target {
            WaiterTarget::Task {
                first_of: Some((winner, index)),
                ..
            } => {
                // SAFETY: `winner` outlives the wait, which has not ended.
                unsafe { &*winner }
                    .compare_exchange(-1, index, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            }
            WaiterTarget::Task { first_of: None, .. } => true,
            WaiterTarget::Callback { .. } => {
                // SAFETY: `future_register_callback` boxed the node.
                drop(unsafe { Box::from_raw(node) });
                true
            }
        };
        if run {
            if first.is_none() {
                first = Some(target);
            } else {
                rest.push(target);
            }
        }
        node = next;
    }
    state.set(status);
    for target in first.into_iter().chain(rest) {
        match target {
            WaiterTarget::Task {
                task, generation, ..
            } => wake(task, generation),
            // SAFETY: `future_register_callback` was given `ctx` for this one call.
            WaiterTarget::Callback { run, ctx } => unsafe { run(ctx) },
        }
    }
    true
}

/// Returns [`FUTURE_PENDING`], or the status `future` settled with. Its result
/// can then be read.
#[inline]
pub unsafe fn future_status(future: *const FutureObject) -> u64 {
    const { assert!(FUTURE_PENDING == 0) };
    // SAFETY: Caller guarantees `future` is a valid, aligned `FutureObject` pointer.
    unsafe { &(*future).state }.get() & FUTURE_SETTLED
}

/// Links `node` to `future` (see [`link_waiter`]).
///
/// # Safety
/// `future` must be valid, and `node` as for [`link_waiter`].
pub unsafe fn future_link_waiter(future: *const FutureObject, node: *mut WaiterNode) -> bool {
    // SAFETY: Forwarded from the caller.
    unsafe { link_waiter(&(*future).state, node) }
}

/// Unlinks `node` from `future` (see [`unlink_waiter`]).
///
/// # Safety
/// `future` must be valid, and `node` as for [`unlink_waiter`].
pub unsafe fn future_unlink_waiter(future: *const FutureObject, node: *mut WaiterNode) -> bool {
    // SAFETY: Forwarded from the caller.
    unsafe { unlink_waiter(&(*future).state, node) }
}

#[inline]
pub unsafe fn future_mark_observed(future: *const FutureObject) {
    // SAFETY: Caller guarantees `future` is a valid `FutureObject` pointer.
    unsafe {
        (*future)
            .flags
            .fetch_or(FutureFlags::OBSERVED.bits(), Ordering::AcqRel);
    }
}

/// [`FutureObject::flags`] bits 16..64 hold the future's settlement sequence
/// number: a process-wide counter value taken when the future settles, so
/// that `await_any` can report the future that settled first when it finds
/// several already settled. `0` means unknown (not settled through
/// [`future_settle`]).
const FUTURE_SETTLE_SEQ_SHIFT: u32 = 16;

static FUTURE_SETTLE_SEQ: AtomicU64 = AtomicU64::new(1);

/// The settlement sequence number of a settled `future` (see
/// `FUTURE_SETTLE_SEQ_SHIFT`); smaller numbers settled earlier, `0` is
/// unknown.
///
/// # Safety
/// `future` must be a valid `FutureObject` whose settled state the caller has
/// observed with `future_status`.
#[inline]
pub(crate) unsafe fn future_settle_seq(future: *const FutureObject) -> u64 {
    // SAFETY: forwarded from the caller.
    unsafe { (*future).flags.load(Ordering::Acquire) >> FUTURE_SETTLE_SEQ_SHIFT }
}

/// Reads `(status, value, context)` from a settled [`FutureObject`].
///
/// # Safety
/// Must only be called after observing `future_status(future) != FUTURE_PENDING`
/// (with `Acquire`/`SeqCst` ordering), which synchronizes with the sole settler's
/// `value` and `trace` writes.
#[inline]
pub unsafe fn future_read_settled(future: *const FutureObject) -> (u64, Value, Value) {
    // SAFETY: `future_status` performs a `SeqCst` load synchronizing with settlement.
    let status = unsafe { future_status(future) };
    // SAFETY: Settled `value` and `trace` are immutable after `state` transitions.
    let val = unsafe { (*future).value.get_relaxed() };
    let ctx = match unsafe { (*future).trace } {
        Some(obj) => unsafe { object_to_value(obj) },
        None => Value::NULL,
    };
    (status, val, ctx)
}

/// Settles `future` with `new_status`, `value` and `context`, and calls
/// `wake_fn(task, generation)` for every task that was waiting. Returns `false`,
/// changing nothing, if it had already settled.
pub unsafe fn future_settle(
    heap: &Heap,
    future: *mut FutureObject,
    new_status: u64,
    value: Value,
    context: Value,
    wake_fn: impl FnMut(*mut BexTask, u32),
) -> bool {
    debug_assert!(
        matches!(new_status, FUTURE_READY | FUTURE_ERROR | FUTURE_CANCELLED),
        "invalid terminal future status {new_status}"
    );
    // SAFETY: Caller guarantees `future` is a valid `FutureObject`. `publish` runs
    // under its lock bit, so nothing else writes these fields.
    unsafe {
        let publish = || {
            let seq = FUTURE_SETTLE_SEQ.fetch_add(1, Ordering::Relaxed);
            (*future)
                .flags
                .fetch_or(seq << FUTURE_SETTLE_SEQ_SHIFT, Ordering::Relaxed);
            (*future).value.store_pub_unbarriered(value);
            (*future).trace = context.as_ptr();
            if value.is_object() || context.is_object() {
                heap.dirty_card_range(future as usize, size_of::<FutureObject>());
            }
            // Nothing is left for `cancel_future` to cancel.
            (*future).task.store(0, Ordering::Release);
        };
        settle_waiters(&(*future).state, new_status, publish, wake_fn)
    }
}

/// Runs `cb(ctx)` once: when `future` settles, or right away if it has. Returns
/// whether `future` was still pending.
///
/// # Safety
/// `future` must be a valid aligned `FutureObject` pointer, and `cb(ctx)` must be
/// safe to invoke once from either the caller or the settling thread.
pub(crate) unsafe fn future_register_callback(
    future: *const FutureObject,
    cb: FutureCallbackFn,
    ctx: *mut c_void,
) -> bool {
    let target = WaiterTarget::Callback { run: cb, ctx };
    let node = Box::into_raw(Box::new(WaiterNode::new(Value::NULL, target)));
    // SAFETY: `future` is valid, and settling it frees the linked node.
    unsafe {
        let pending = future_link_waiter(future, node);
        if !pending {
            drop(Box::from_raw(node));
            cb(ctx);
        }
        pending
    }
}

#[inline]
pub fn value_as_future(val: Value) -> Option<*mut FutureObject> {
    // SAFETY: `value_layout` inspects `Value` tag bits and header safely.
    if unsafe { value_layout(val) } == Some(ObjectLayout::Future) {
        val.as_ptr()
            .map(|p| p.addr().as_ptr().cast::<FutureObject>())
    } else {
        None
    }
}

/// Returns (or atomically assigns) a permanent, settlement-invariant and
/// GC-relocation-invariant non-zero identity ID stored in [`FutureObject::identity_id`].
#[inline]
pub unsafe fn future_identity_id(fut: *mut FutureObject) -> u32 {
    // SAFETY: Caller guarantees `fut` is a valid `FutureObject` pointer.
    let atom = unsafe { &(*fut).identity_id };
    bex2_abi::lazy_object_identity_id_u32(atom)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use bex2_heap::Heap;

    use super::*;

    unsafe extern "C" fn bump_counter(ctx: *mut c_void) {
        // SAFETY: Test passes pointer to a live `AtomicUsize`.
        unsafe { (*(ctx.cast::<AtomicUsize>())).fetch_add(1, Ordering::SeqCst) };
    }

    #[test]
    fn future_register_callback_pending_then_settle() {
        let heap = Heap::new();
        let fut = Box::into_raw(Box::new(FutureObject::new(0)));
        let hits = AtomicUsize::new(0);

        let registered = unsafe {
            future_register_callback(fut, bump_counter, (&raw const hits).cast_mut().cast())
        };
        assert!(registered, "pending future must register callback");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_ne!(unsafe { (*fut).state.load(Ordering::SeqCst) }, 0);

        let settled = unsafe {
            future_settle(
                &heap,
                fut,
                FUTURE_READY,
                Value::int(42),
                Value::NULL,
                |_, _| panic!("callback waiter must not invoke wake_fn"),
            )
        };
        assert!(settled);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // SAFETY: `fut` was allocated via `Box::into_raw` above.
        unsafe { drop(Box::from_raw(fut)) };
    }

    #[test]
    fn future_register_callback_already_settled_invokes_immediately() {
        let heap = Heap::new();
        let fut = Box::into_raw(Box::new(FutureObject::new(0)));
        let settled = unsafe {
            future_settle(
                &heap,
                fut,
                FUTURE_READY,
                Value::int(7),
                Value::NULL,
                |_, _| {},
            )
        };
        assert!(settled);

        let hits = AtomicUsize::new(0);
        let registered = unsafe {
            future_register_callback(fut, bump_counter, (&raw const hits).cast_mut().cast())
        };
        assert!(!registered, "already-settled future returns false");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // SAFETY: `fut` was allocated via `Box::into_raw` above.
        unsafe { drop(Box::from_raw(fut)) };
    }
}
