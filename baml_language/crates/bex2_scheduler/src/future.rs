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

pub const WAITER_KIND_CALLBACK: u32 = 2;

pub type FutureCallbackFn = unsafe extern "C" fn(ctx: *mut c_void);

pub const LOCAL_WAITER_CACHE_CAP: usize = 64;

pub const LOCAL_WAITER_CACHE_BATCH: usize = 32;

#[repr(C, align(8))]
pub struct WaiterNode {
    pub next: AtomicUsize,
    pub refs: AtomicU32,
    pub kind: u32,
    pub target: usize,
    pub index_or_gen: u64,
}

const _: () = assert!(size_of::<WaiterNode>() == 16 + 2 * size_of::<usize>());
const _: () = assert!(align_of::<WaiterNode>() >= 8);

unsafe impl Send for WaiterNode {}
unsafe impl Sync for WaiterNode {}

pub struct AwaitAnyGroup {
    pub winner: AtomicI64,
    pub task: *mut BexTask,
    pub task_gen: u32,
    pub refs: AtomicU32,
}

unsafe impl Send for AwaitAnyGroup {}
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
        self.refs.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn try_win(&self, idx: i64) -> bool {
        self.winner
            .compare_exchange(-1, idx, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    #[inline]
    pub fn winner(&self) -> Option<i64> {
        let w = self.winner.load(Ordering::SeqCst);
        if w >= 0 { Some(w) } else { None }
    }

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

const WAITERS_PER_SLAB: usize = 512;

struct WaiterPoolState {
    slabs: Vec<Box<[WaiterNode; WAITERS_PER_SLAB]>>,
    free_list: Vec<*mut WaiterNode>,
}

unsafe impl Send for WaiterPoolState {}

pub struct WaiterPool {
    inner: Mutex<WaiterPoolState>,
    live_count: AtomicUsize,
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
        unsafe {
            (*node).next.store(0, Ordering::Relaxed);
            (*node).refs.store(2, Ordering::Release);
            (*node).kind = kind;
            (*node).target = target;
            (*node).index_or_gen = index_or_gen;
        }
    }

    fn grow_slab_locked(guard: &mut WaiterPoolState) {
        let mut uninit: Box<std::mem::MaybeUninit<[WaiterNode; WAITERS_PER_SLAB]>> =
            Box::new_uninit();
        let base_ptr = uninit.as_mut_ptr().cast::<WaiterNode>();
        for i in 0..WAITERS_PER_SLAB {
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
        let (kind, target) = unsafe { ((*node).kind, (*node).target) };
        if kind == WAITER_KIND_AWAIT_ANY && target != 0 {
            unsafe { AwaitAnyGroup::release(target as *mut AwaitAnyGroup) };
        }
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
        let prev = unsafe { (*node).refs.fetch_sub(1, Ordering::AcqRel) };
        debug_assert!(prev >= 1, "WaiterNode double-release");
        if prev == 1 {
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
        let prev = unsafe { (*node).refs.fetch_sub(1, Ordering::AcqRel) };
        debug_assert!(prev >= 1, "WaiterNode double-release");
        if prev == 1 {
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

#[inline]
pub unsafe fn future_status(future: *const FutureObject) -> u64 {
    let raw = unsafe { (*future).state.load(Ordering::SeqCst) };
    if (raw & FUTURE_SETTLED) == 0 {
        FUTURE_PENDING
    } else {
        raw
    }
}

#[inline]
pub unsafe fn future_mark_observed(future: *const FutureObject) {
    unsafe {
        (*future)
            .flags
            .fetch_or(FutureFlags::OBSERVED.bits(), Ordering::AcqRel);
    }
}

const FUTURE_FLAG_SETTLING: u64 = FutureFlags::SETTLING.bits();

const FUTURE_SETTLE_SEQ_SHIFT: u32 = 16;

static FUTURE_SETTLE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[inline]
pub unsafe fn future_settle_seq(future: *const FutureObject) -> u64 {
    unsafe { (*future).flags.load(Ordering::Acquire) >> FUTURE_SETTLE_SEQ_SHIFT }
}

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

    let prev_flags = unsafe {
        (*future)
            .flags
            .fetch_or(FUTURE_FLAG_SETTLING, Ordering::AcqRel)
    };
    if (prev_flags & FUTURE_FLAG_SETTLING) != 0 {
        return false;
    }
    let seq = FUTURE_SETTLE_SEQ.fetch_add(1, Ordering::Relaxed) & ((1 << 48) - 1);
    unsafe {
        (*future)
            .flags
            .fetch_or(seq << FUTURE_SETTLE_SEQ_SHIFT, Ordering::AcqRel);
    }

    unsafe {
        (*future).value.store_pub_unbarriered(value);
        (*future).trace = context.as_ptr();
        if value.is_object() || context.is_object() {
            heap.dirty_card_range(future as usize, size_of::<FutureObject>());
        }
    }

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

    unsafe { (*future).task.store(0, Ordering::Release) };

    let mut cur = waiter_head;
    while cur != 0 {
        let node = cur as *mut WaiterNode;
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
            WAITER_KIND_CALLBACK if index_or_gen != 0 => {
                #[allow(clippy::cast_possible_truncation)]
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

pub unsafe fn future_settle(
    heap: &Heap,
    future: *mut FutureObject,
    new_status: u64,
    value: Value,
    context: Value,
    waiter_pool: &WaiterPool,
    wake_fn: impl FnMut(*mut BexTask, u32),
) -> bool {
    unsafe {
        future_settle_with_release(heap, future, new_status, value, context, wake_fn, |node| {
            waiter_pool.release(node);
        })
    }
}

pub unsafe fn future_register_callback(
    waiter_pool: &WaiterPool,
    future: *const FutureObject,
    cb: FutureCallbackFn,
    ctx: *mut c_void,
) -> bool {
    let node = waiter_pool.acquire(WAITER_KIND_CALLBACK, ctx as usize, cb as usize as u64);
    if unsafe { future_try_push_waiter(future, node) }.is_ok() {
        unsafe { waiter_pool.release(node) };
        true
    } else {
        unsafe { discard_unregistered_waiter(waiter_pool, node) };
        unsafe { cb(ctx) };
        false
    }
}

#[inline]
pub unsafe fn discard_unregistered_waiter(waiter_pool: &WaiterPool, node: *mut WaiterNode) {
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
    unsafe {
        waiter_pool.release_for_worker(local, node);
        waiter_pool.release_for_worker(local, node);
    }
}

#[inline]
pub fn value_as_future(val: Value) -> Option<*mut FutureObject> {
    if unsafe { value_layout(val) } == Some(ObjectLayout::Future) {
        val.as_ptr()
            .map(|p| p.addr().as_ptr().cast::<FutureObject>())
    } else {
        None
    }
}

#[inline]
pub unsafe fn future_identity_id(fut: *mut FutureObject) -> u32 {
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

        unsafe { drop(Box::from_raw(fut)) };
    }
}
