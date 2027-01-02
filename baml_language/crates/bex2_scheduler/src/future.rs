use std::{
    ffi::c_void,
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

pub const WAITER_KIND_SINGLE: u32 = 0;

pub const WAITER_KIND_AWAIT_ANY: u32 = 1;

/// `WaiterNode::kind` for a one-shot Rust callback invoked upon settlement
/// (`target` = `ctx: *mut c_void`, `index_or_gen` = `FutureCallbackFn as usize as u64`).
///
/// Used by `baml_native_rt_call_start` to wake a Rust `Future` on both native and
/// stackless wasm without spawning a stackful watcher task.
pub const WAITER_KIND_CALLBACK: u32 = 2;

pub type FutureCallbackFn = unsafe extern "C" fn(ctx: *mut c_void);

pub const LOCAL_WAITER_CACHE_CAP: usize = 64;

pub const LOCAL_WAITER_CACHE_BATCH: usize = 32;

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
    pub next: AtomicUsize,
    pub refs: AtomicU32,
    pub kind: u32,
    /// `*mut BexTask` (`WAITER_KIND_SINGLE`), `*mut AwaitAnyGroup` (`WAITER_KIND_AWAIT_ANY`),
    /// or `ctx: *mut c_void` (`WAITER_KIND_CALLBACK`).
    pub target: usize,
    /// Task generation (`WAITER_KIND_SINGLE`), future array index (`WAITER_KIND_AWAIT_ANY`),
    /// or [`FutureCallbackFn`] pointer (`WAITER_KIND_CALLBACK`).
    pub index_or_gen: u64,
}

const _: () = assert!(size_of::<WaiterNode>() == 16 + 2 * size_of::<usize>());
const _: () = assert!(align_of::<WaiterNode>() >= 8);

// SAFETY: `WaiterNode` fields are initialized before publication via Release/SeqCst
// CAS on `FutureObject::state` and freed only when `refs` drops `1 -> 0` (AcqRel).
unsafe impl Send for WaiterNode {}
// SAFETY: Concurrent access is synchronized by `FutureObject::state` and `refs`.
unsafe impl Sync for WaiterNode {}

pub struct AwaitAnyGroup {
    pub winner: AtomicI64,
    pub task: *mut BexTask,
    /// Expected [`BexTask::generation`] to guard against recycled-slot ABA.
    pub task_gen: u32,
    /// Reference count: `1` owned by the awaiting `BexTask` + `1` per registered `WaiterNode`.
    pub refs: AtomicU32,
}

// SAFETY: `AwaitAnyGroup` fields `task`/`task_gen` are immutable; `winner` and `refs` are atomic.
unsafe impl Send for AwaitAnyGroup {}
// SAFETY: Concurrent access is synchronized via `winner` and `refs`.
unsafe impl Sync for AwaitAnyGroup {}

impl AwaitAnyGroup {
    pub fn allocate(task: *mut BexTask, task_gen: u32) -> *mut Self {
        Box::into_raw(Box::new(Self {
            winner: AtomicI64::new(-1),
            task,
            task_gen,
            refs: AtomicU32::new(1),
        }))
    }

    #[inline]
    pub fn add_ref(&self) {
        // Relaxed: caller already holds a live reference so refcount cannot reach 0.
        self.refs.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn try_win(&self, idx: i64) -> bool {
        // SeqCst pairs with post-TASK_PARKING Dekker checks on ARM64.
        self.winner
            .compare_exchange(-1, idx, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    #[inline]
    pub fn winner(&self) -> Option<i64> {
        // SeqCst pairs with `try_win` for ARM64 Dekker parking check.
        let w = self.winner.load(Ordering::SeqCst);
        if w >= 0 { Some(w) } else { None }
    }

    #[inline]
    pub unsafe fn release(group: *mut Self) {
        if group.is_null() {
            return;
        }
        // SAFETY: Caller transfers one live reference to `group`. AcqRel ensures
        // all prior accesses happen-before dropping the box on the `1 -> 0` edge.
        let prev = unsafe { (*group).refs.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            // SAFETY: Last reference dropped; `group` was created via `Box::into_raw`.
            unsafe { drop(Box::from_raw(group)) };
        }
    }
}

const WAITERS_PER_SLAB: usize = 512;

struct WaiterPoolState {
    slabs: Vec<Box<[WaiterNode; WAITERS_PER_SLAB]>>,
    free_list: Vec<*mut WaiterNode>,
}

// SAFETY: `WaiterPoolState` is only accessed while holding `WaiterPool::inner`.
unsafe impl Send for WaiterPoolState {}

pub struct WaiterPool {
    inner: Mutex<WaiterPoolState>,
    live_count: AtomicUsize,
}

// SAFETY: All interior state is guarded by `inner` mutex or atomics.
unsafe impl Send for WaiterPool {}
// SAFETY: Concurrent access is synchronized by `inner` mutex or atomics.
unsafe impl Sync for WaiterPool {}

impl WaiterPool {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(WaiterPoolState {
                slabs: Vec::new(),
                free_list: Vec::new(),
            }),
            live_count: AtomicUsize::new(0),
        }
    }

    #[inline]
    fn init_node(node: *mut WaiterNode, kind: u32, target: usize, index_or_gen: u64) {
        debug_assert_eq!(
            (node as usize as u64) & FUTURE_SETTLED,
            0,
            "WaiterNode must have low 2 bits clear"
        );
        // SAFETY: `node` was exclusively popped from a free list and is not visible
        // to any other thread until published onto a `FutureObject`.
        unsafe {
            (*node).next.store(0, Ordering::Relaxed);
            // Release initializes `refs = 2` before publishing `node`.
            (*node).refs.store(2, Ordering::Release);
            (*node).kind = kind;
            (*node).target = target;
            (*node).index_or_gen = index_or_gen;
        }
    }

    fn grow_slab_locked(guard: &mut WaiterPoolState) {
        // Allocate directly on the heap via `Box::new_uninit` so `[WaiterNode; 256]`
        // is never placed on a `BexTaskStack`.
        let mut uninit: Box<std::mem::MaybeUninit<[WaiterNode; WAITERS_PER_SLAB]>> =
            Box::new_uninit();
        let base_ptr = uninit.as_mut_ptr().cast::<WaiterNode>();
        for i in 0..WAITERS_PER_SLAB {
            // SAFETY: `base_ptr.add(i)` is a valid uninitialized element inside `uninit`.
            unsafe {
                ptr::write(
                    base_ptr.add(i),
                    WaiterNode {
                        next: AtomicUsize::new(0),
                        refs: AtomicU32::new(0),
                        kind: 0,
                        target: 0,
                        index_or_gen: 0,
                    },
                );
            }
        }
        // SAFETY: Every element `0..WAITERS_PER_SLAB` was initialized above.
        let mut slab: Box<[WaiterNode; WAITERS_PER_SLAB]> = unsafe { uninit.assume_init() };
        guard.free_list.reserve(WAITERS_PER_SLAB);
        for i in (0..WAITERS_PER_SLAB).rev() {
            guard.free_list.push(&raw mut slab[i]);
        }
        guard.slabs.push(slab);
    }

    pub fn acquire(&self, kind: u32, target: usize, index_or_gen: u64) -> *mut WaiterNode {
        let node = {
            let mut guard = self.inner.lock().unwrap();
            if guard.free_list.is_empty() {
                Self::grow_slab_locked(&mut guard);
            }
            guard.free_list.pop().expect("slab just grew")
        };
        self.live_count.fetch_add(1, Ordering::Relaxed);
        Self::init_node(node, kind, target, index_or_gen);
        node
    }

    #[inline]
    pub fn acquire_for_worker(
        &self,
        local: &mut Vec<*mut WaiterNode>,
        kind: u32,
        target: usize,
        index_or_gen: u64,
    ) -> *mut WaiterNode {
        let node = if let Some(ptr) = local.pop() {
            ptr
        } else {
            let mut guard = self.inner.lock().unwrap();
            if guard.free_list.len() < LOCAL_WAITER_CACHE_BATCH {
                Self::grow_slab_locked(&mut guard);
            }
            let take = LOCAL_WAITER_CACHE_BATCH.min(guard.free_list.len());
            let split_at = guard.free_list.len() - take;
            local.extend(guard.free_list.drain(split_at..));
            local.pop().expect("batch refill populated local cache")
        };
        self.live_count.fetch_add(1, Ordering::Relaxed);
        Self::init_node(node, kind, target, index_or_gen);
        node
    }

    #[inline]
    unsafe fn finalize_zero_ref_node(node: *mut WaiterNode) {
        // SAFETY: `refs` just transitioned `1 -> 0` with `AcqRel`, so this thread has
        // exclusive ownership of `node`.
        let (kind, target) = unsafe { ((*node).kind, (*node).target) };
        if kind == WAITER_KIND_AWAIT_ANY && target != 0 {
            // SAFETY: `target` is a valid `*mut AwaitAnyGroup` for `WAITER_KIND_AWAIT_ANY`.
            unsafe { AwaitAnyGroup::release(target as *mut AwaitAnyGroup) };
        }
        // SAFETY: Exclusive ownership after `1 -> 0`.
        unsafe {
            (*node).next.store(0, Ordering::Relaxed);
            (*node).target = 0;
            (*node).index_or_gen = 0;
        }
    }

    pub unsafe fn release(&self, node: *mut WaiterNode) {
        if node.is_null() {
            return;
        }
        // SAFETY: Caller transfers one live reference to `node`. AcqRel ensures all
        // prior reads/writes on `node` happen-before reuse.
        let prev = unsafe { (*node).refs.fetch_sub(1, Ordering::AcqRel) };
        debug_assert!(prev >= 1, "WaiterNode double-release");
        if prev == 1 {
            // SAFETY: Sole owner after `1 -> 0`.
            unsafe { Self::finalize_zero_ref_node(node) };
            self.live_count.fetch_sub(1, Ordering::Relaxed);
            self.inner.lock().unwrap().free_list.push(node);
        }
    }

    #[inline]
    pub unsafe fn release_for_worker(
        &self,
        local: &mut Vec<*mut WaiterNode>,
        node: *mut WaiterNode,
    ) {
        if node.is_null() {
            return;
        }
        // SAFETY: Caller transfers one live reference to `node`.
        let prev = unsafe { (*node).refs.fetch_sub(1, Ordering::AcqRel) };
        debug_assert!(prev >= 1, "WaiterNode double-release");
        if prev == 1 {
            // SAFETY: Sole owner after `1 -> 0`.
            unsafe { Self::finalize_zero_ref_node(node) };
            self.live_count.fetch_sub(1, Ordering::Relaxed);
            if local.len() >= LOCAL_WAITER_CACHE_CAP {
                self.spill_worker_cache(local, LOCAL_WAITER_CACHE_BATCH);
            }
            local.push(node);
        }
    }

    pub fn spill_worker_cache(&self, local: &mut Vec<*mut WaiterNode>, count: usize) {
        let take = count.min(local.len());
        if take == 0 {
            return;
        }
        let split_at = local.len() - take;
        let mut guard = self.inner.lock().unwrap();
        guard.free_list.extend(local.drain(split_at..));
    }

    #[inline]
    pub fn live_count(&self) -> usize {
        self.live_count.load(Ordering::Acquire)
    }
}

impl Default for WaiterPool {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns the settlement status (`FUTURE_PENDING`, `FUTURE_READY`,
/// `FUTURE_ERROR`, or `FUTURE_CANCELLED`) with `SeqCst` ordering so post-`TASK_PARKING`
/// Dekker checks on ARM64 cannot reorder before the `TASK_PARKING` store.
#[inline]
pub unsafe fn future_status(future: *const FutureObject) -> u64 {
    // SAFETY: Caller guarantees `future` is a valid, aligned `FutureObject` pointer.
    let raw = unsafe { (*future).state.load(Ordering::SeqCst) };
    if (raw & FUTURE_SETTLED) == 0 {
        FUTURE_PENDING
    } else {
        raw
    }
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

/// Whether [`future_mark_observed`] was called on this future.
#[inline]
pub unsafe fn future_is_observed(future: *const FutureObject) -> bool {
    // SAFETY: Caller guarantees `future` is a valid `FutureObject` pointer.
    let flags = unsafe { (*future).flags.load(Ordering::Acquire) };
    flags & FutureFlags::OBSERVED.bits() != 0
}

/// Bit 1 of [`FutureObject::flags`]: claimed atomically by the winning settler
/// before writing `value` and `trace`, preventing racing settlers from clobbering
/// an already-settled future's payload.
const FUTURE_FLAG_SETTLING: u64 = FutureFlags::SETTLING.bits();

/// [`FutureObject::flags`] bits 16..64 hold the future's settlement sequence
/// number: a process-wide counter value taken when the future settles, so
/// that `await_any` can report the future that settled first when it finds
/// several already settled. `0` means unknown (not settled through
/// [`future_settle_with_release`]).
const FUTURE_SETTLE_SEQ_SHIFT: u32 = 16;

static FUTURE_SETTLE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The settlement sequence number of a settled `future` (see
/// `FUTURE_SETTLE_SEQ_SHIFT`); smaller numbers settled earlier, `0` is
/// unknown.
///
/// # Safety
/// `future` must be a valid `FutureObject` whose settled state the caller has
/// observed with `future_status`.
#[inline]
pub unsafe fn future_settle_seq(future: *const FutureObject) -> u64 {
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
    // SAFETY: Caller guarantees `future` and `node` are valid aligned pointers.
    let state = unsafe { &(*future).state };
    let mut head = state.load(Ordering::SeqCst);
    loop {
        if (head & FUTURE_SETTLED) != 0 {
            return Err(());
        }
        #[allow(clippy::cast_possible_truncation)]
        // SAFETY: `node` is exclusively held by caller until CAS publishes it.
        unsafe {
            (*node).next.store(head as usize, Ordering::Relaxed);
        }
        // SeqCst CAS publishes `node` onto the Treiber stack and pairs with `future_settle`.
        match state.compare_exchange_weak(head, node_u64, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Ok(()),
            Err(observed) => head = observed,
        }
    }
}

/// Atomically settles `future` (`pending/waiter_head -> new_status`), publishes
/// `(value, context)` with publication-safe 128-bit stores, detaches `task`,
/// and invokes `wake_fn(task, gen)` for every waiter popped from the Treiber
/// stack before releasing the future's reference on each [`WaiterNode`] via `release_fn`.
pub unsafe fn future_settle_with_release(
    heap: &Heap,
    future: *mut FutureObject,
    new_status: u64,
    value: Value,
    context: Value,
    mut wake_fn: impl FnMut(*mut BexTask, u32),
    mut release_fn: impl FnMut(*mut WaiterNode),
) -> bool {
    debug_assert!(
        matches!(new_status, FUTURE_READY | FUTURE_ERROR | FUTURE_CANCELLED),
        "invalid terminal future status {new_status}"
    );

    // Claim exclusive single-writer settlement FIRST so racing settlers (e.g.
    // `fut.cancel()` racing with normal completion) never clobber `value` or `trace`.
    // SAFETY: Caller guarantees `future` is a valid `FutureObject`.
    let prev_flags = unsafe {
        (*future)
            .flags
            .fetch_or(FUTURE_FLAG_SETTLING, Ordering::AcqRel)
    };
    if (prev_flags & FUTURE_FLAG_SETTLING) != 0 {
        return false;
    }
    let seq = FUTURE_SETTLE_SEQ.fetch_add(1, Ordering::Relaxed) & ((1 << 48) - 1);
    // SAFETY: as above.
    unsafe {
        (*future)
            .flags
            .fetch_or(seq << FUTURE_SETTLE_SEQ_SHIFT, Ordering::AcqRel);
    }

    // Sole writer of `value` and `trace`: publish both BEFORE transitioning `state`
    // (readers SeqCst/Acquire-load `state`) and dirty `future`'s cards for the
    // generational write barrier.
    // SAFETY: Exclusive settlement ownership via `FUTURE_FLAG_SETTLING`.
    unsafe {
        (*future).value.store_pub_unbarriered(value);
        (*future).trace = context.as_ptr();
        if value.is_object() || context.is_object() {
            heap.dirty_card_range(future as usize, size_of::<FutureObject>());
        }
    }

    // Single compare_exchange loop atomically transitions pending/waiters -> `new_status`
    // and claims the entire Treiber waiter list.
    // SAFETY: `future` is valid; SeqCst CAS publishes `value`/`trace` and steals waiters.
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
    // SAFETY: `future` is valid; Release synchronizes with `cancel_future`'s Acquire load.
    unsafe { (*future).task.store(0, Ordering::Release) };

    let mut cur = waiter_head;
    while cur != 0 {
        let node = cur as *mut WaiterNode;
        // SAFETY: We hold the FutureObject's live reference on `node` until `release_fn(node)`.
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
                // SAFETY: `node` keeps `group` alive via its `AwaitAnyGroup` reference.
                if unsafe { (*group).try_win(index_or_gen as i64) } {
                    let task = unsafe { (*group).task };
                    let task_gen = unsafe { (*group).task_gen };
                    wake_fn(task, task_gen);
                }
            }
            WAITER_KIND_CALLBACK if index_or_gen != 0 => {
                #[allow(clippy::cast_possible_truncation)]
                // SAFETY: `future_register_callback` stored a valid `FutureCallbackFn`
                // and transfers ownership of `ctx` to this single invocation.
                let cb: FutureCallbackFn = unsafe { std::mem::transmute(index_or_gen as usize) };
                unsafe { cb(target as *mut c_void) };
            }
            _ => {}
        }

        release_fn(node);
        cur = next;
    }

    true
}

/// After settling `future` with `FUTURE_READY` or `FUTURE_ERROR`, checks
/// whether the owning handle was already dropped (`FutureFlags::HANDLE_DROPPED`)
/// without being observed (`FutureFlags::OBSERVED`). If so, atomically claims
/// `FutureFlags::PAYLOAD_DROPPED`, swaps `future.value` to `Value::NULL`, and
/// returns `Some(value)` so the settling worker can deterministically drop it.
///
/// Must be called AFTER `future_settle_with_release` has transitioned `state`
/// with `SeqCst` ordering so the Dekker pair with `baml_rt_drop_step`'s
/// `SeqCst` `fetch_or(HANDLE_DROPPED)` + `load(state)` cannot miss a drop.
///
/// # Safety
/// `future` must be a valid `FutureObject` pointer that has already transitioned
/// to a terminal `FUTURE_READY` or `FUTURE_ERROR` state.
#[inline]
pub unsafe fn future_take_dropped_handle_payload(future: *mut FutureObject) -> Option<Value> {
    // SAFETY: Caller guarantees `future` is a valid settled `FutureObject`.
    let flags = unsafe { (*future).flags.load(Ordering::SeqCst) };
    if (flags & FutureFlags::HANDLE_DROPPED.bits()) == 0
        || (flags & (FutureFlags::OBSERVED.bits() | FutureFlags::PAYLOAD_DROPPED.bits())) != 0
    {
        return None;
    }
    // SAFETY: Atomically claim the payload so a racing `baml_rt_drop_step` cannot double-drop.
    let prev = unsafe {
        (*future)
            .flags
            .fetch_or(FutureFlags::PAYLOAD_DROPPED.bits(), Ordering::AcqRel)
    };
    if (prev & (FutureFlags::OBSERVED.bits() | FutureFlags::PAYLOAD_DROPPED.bits())) != 0 {
        return None;
    }
    // SAFETY: writing `Value::NULL` (non-object) requires no GC write barrier.
    Some(unsafe { (*future).value.swap_unbarriered(Value::NULL) })
}

pub unsafe fn future_settle(
    heap: &Heap,
    future: *mut FutureObject,
    new_status: u64,
    value: Value,
    context: Value,
    waiter_pool: &WaiterPool,
    wake_fn: impl FnMut(*mut BexTask, u32),
) -> bool {
    // SAFETY: Delegates directly to `future_settle_with_release`.
    unsafe {
        future_settle_with_release(heap, future, new_status, value, context, wake_fn, |node| {
            waiter_pool.release(node);
        })
    }
}

/// Registers a one-shot callback `cb(ctx)` to be invoked when `future` settles.
///
/// Guarantees **exactly-once** invocation of `cb(ctx)`:
/// - If `future` is still pending, pushes a [`WAITER_KIND_CALLBACK`] waiter onto
///   `future`'s Treiber stack and returns `true` (`cb(ctx)` will run when
///   `future_settle_with_release` settles `future`).
/// - If `future` has already settled, invokes `cb(ctx)` immediately before returning
///   `false` (without leaking the [`WaiterNode`]).
///
/// # Safety
/// `future` must be a valid aligned `FutureObject` pointer, and `cb(ctx)` must be
/// safe to invoke once from either the caller or the settling thread.
pub unsafe fn future_register_callback(
    waiter_pool: &WaiterPool,
    future: *const FutureObject,
    cb: FutureCallbackFn,
    ctx: *mut c_void,
) -> bool {
    let node = waiter_pool.acquire(WAITER_KIND_CALLBACK, ctx as usize, cb as usize as u64);
    // SAFETY: `future` and `node` are valid aligned pointers.
    if unsafe { future_try_push_waiter(future, node) }.is_ok() {
        // Release the caller's side of `refs = 2`; `future`'s Treiber stack owns
        // the remaining reference and releases it after calling `cb(ctx)`.
        // SAFETY: Caller owns ref 2 of `node`.
        unsafe { waiter_pool.release(node) };
        true
    } else {
        // SAFETY: `future` was already settled and did not take ownership of `node`.
        unsafe { discard_unregistered_waiter(waiter_pool, node) };
        // SAFETY: Caller transferred ownership of `ctx` to this single invocation.
        unsafe { cb(ctx) };
        false
    }
}

/// Drops a `WaiterNode` twice (for the case where `future_try_push_waiter` returned `Err`
/// because the future had already settled before taking ownership).
#[inline]
pub unsafe fn discard_unregistered_waiter(waiter_pool: &WaiterPool, node: *mut WaiterNode) {
    // SAFETY: Caller owns both references of the newly acquired, unregistered `node`.
    unsafe {
        waiter_pool.release(node);
        waiter_pool.release(node);
    }
}

#[inline]
pub unsafe fn discard_unregistered_waiter_for_worker(
    waiter_pool: &WaiterPool,
    local: &mut Vec<*mut WaiterNode>,
    node: *mut WaiterNode,
) {
    // SAFETY: Caller owns both references of the newly acquired, unregistered `node`.
    unsafe {
        waiter_pool.release_for_worker(local, node);
        waiter_pool.release_for_worker(local, node);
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

const _: () = assert!(ptr::null::<WaiterNode>().is_null());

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
        let pool = WaiterPool::new();
        let fut = Box::into_raw(Box::new(FutureObject::new(0)));
        let hits = AtomicUsize::new(0);

        let registered = unsafe {
            future_register_callback(
                &pool,
                fut,
                bump_counter,
                (&raw const hits).cast_mut().cast(),
            )
        };
        assert!(registered, "pending future must register callback");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(pool.live_count(), 1);

        let settled = unsafe {
            future_settle(
                &heap,
                fut,
                FUTURE_READY,
                Value::int(42),
                Value::NULL,
                &pool,
                |_, _| panic!("callback waiter must not invoke wake_fn"),
            )
        };
        assert!(settled);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(pool.live_count(), 0);

        // SAFETY: `fut` was allocated via `Box::into_raw` above.
        unsafe { drop(Box::from_raw(fut)) };
    }

    #[test]
    fn future_register_callback_already_settled_invokes_immediately() {
        let heap = Heap::new();
        let pool = WaiterPool::new();
        let fut = Box::into_raw(Box::new(FutureObject::new(0)));
        let settled = unsafe {
            future_settle(
                &heap,
                fut,
                FUTURE_READY,
                Value::int(7),
                Value::NULL,
                &pool,
                |_, _| {},
            )
        };
        assert!(settled);

        let hits = AtomicUsize::new(0);
        let registered = unsafe {
            future_register_callback(
                &pool,
                fut,
                bump_counter,
                (&raw const hits).cast_mut().cast(),
            )
        };
        assert!(!registered, "already-settled future returns false");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(pool.live_count(), 0);

        // SAFETY: `fut` was allocated via `Box::into_raw` above.
        unsafe { drop(Box::from_raw(fut)) };
    }

    #[test]
    fn future_take_dropped_handle_payload_claims_once_when_handle_dropped_before_settle() {
        let heap = Heap::new();
        let pool = WaiterPool::new();
        let fut = Box::into_raw(Box::new(FutureObject::new(0)));

        // Simulate `baml_rt_drop_step` dropping the pending handle before settlement.
        unsafe {
            (*fut)
                .flags
                .fetch_or(FutureFlags::HANDLE_DROPPED.bits(), Ordering::SeqCst);
        }

        let settled = unsafe {
            future_settle(
                &heap,
                fut,
                FUTURE_READY,
                Value::int(99),
                Value::NULL,
                &pool,
                |_, _| {},
            )
        };
        assert!(settled);

        let claimed = unsafe { future_take_dropped_handle_payload(fut) };
        assert_eq!(claimed.and_then(Value::as_int), Some(99));
        // Second claim must return None (preventing double-drop).
        assert!(unsafe { future_take_dropped_handle_payload(fut) }.is_none());
        // Value slot must have been cleared to NULL.
        assert!(unsafe { (*fut).value.get_relaxed() }.is_null());

        // SAFETY: `fut` was allocated via `Box::into_raw` above.
        unsafe { drop(Box::from_raw(fut)) };
    }

    #[test]
    fn future_take_dropped_handle_payload_skips_observed_and_live_handles() {
        let heap = Heap::new();
        let pool = WaiterPool::new();

        // Live (not dropped) handle: must not claim payload.
        let fut_live = Box::into_raw(Box::new(FutureObject::new(0)));
        assert!(unsafe {
            future_settle(
                &heap,
                fut_live,
                FUTURE_READY,
                Value::int(11),
                Value::NULL,
                &pool,
                |_, _| {},
            )
        });
        assert!(unsafe { future_take_dropped_handle_payload(fut_live) }.is_none());
        unsafe { drop(Box::from_raw(fut_live)) };

        // Observed handle even if HANDLE_DROPPED is also set: must not claim payload.
        let fut_obs = Box::into_raw(Box::new(FutureObject::new(0)));
        unsafe {
            (*fut_obs).flags.fetch_or(
                FutureFlags::OBSERVED.bits() | FutureFlags::HANDLE_DROPPED.bits(),
                Ordering::SeqCst,
            );
        }
        assert!(unsafe {
            future_settle(
                &heap,
                fut_obs,
                FUTURE_READY,
                Value::int(22),
                Value::NULL,
                &pool,
                |_, _| {},
            )
        });
        assert!(unsafe { future_take_dropped_handle_payload(fut_obs) }.is_none());
        unsafe { drop(Box::from_raw(fut_obs)) };
    }
}
