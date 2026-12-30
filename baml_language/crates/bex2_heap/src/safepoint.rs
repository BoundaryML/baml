//! Pure GC Stop-The-World [`SafepointCoordinator`], minimal C-ABI
//! [`MutatorHeader`], and cache-line-isolated [`Mutator`] with typed allocators
//! for every `bex2_heap_types` object layout.

use std::{
    any::TypeId,
    ffi::c_void,
    mem::{align_of, offset_of, size_of},
    num::NonZeroU64,
    ptr::{self, NonNull},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
};

use baml_type::RealizedTy;
use bex2_heap_types::{
    AbiAtomicUsize, AbiMutPtr, ArrayObject, ArrayStorageObject, BigIntObject, BoundMethodObject,
    BytesObject, CalleeLayout, CellObject, ClassObject, ClosureCapture, ClosureObject, EntryPoint,
    FutureObject, HostClosureObject, InstanceObject, MapEntriesObject, MapIndexObject, MapObject,
    Object, ObjectLayout, RawFunctionObject, RealizedFunctionObject, RustInstanceData,
    RustInstanceObject, SharedStr, SmallStringObject, StringHash, StringObject, StringSliceObject,
    ThinArc, ThinPtr, TupleObject, TupleSlot, TypeHead, TypeObject, Value, write_header,
};

use crate::{
    collector::{
        CollectOutcome, ExtraRootVisitorFn, ExtraStackMapRootVisitorFn, ExtraWeakRootVisitorFn,
        GcMode, MutatorRootSet, RootVisitor, StopTheWorldRoots, collect_stop_the_world_with_mode,
    },
    heap::{Heap, compute_tlab_size, is_droppable_layout, is_noscan_layout},
    large_object_space::LARGE_OBJECT_THRESHOLD,
    layout::{
        VALUE_ALIGN, array_storage_alloc_size, bigint_alloc_size, bound_method_alloc_size,
        checked_align_up_16, closure_alloc_size, host_closure_alloc_size, instance_alloc_size,
        map_entries_alloc_size, map_index_alloc_size, prefix_mut, realized_function_alloc_size,
        rust_instance_alloc_size, thin_from_raw, tuple_alloc_size,
    },
    proofs::{NoGc, StwGuard},
    sentinels::Sentinels,
    stack_maps::{AnchorSegment, ROOT_IS_VALUE, StackMaps},
};

/// Mutator is executing managed/BAML code and must reach a safepoint for STW GC.
pub const SAFEPOINT_RUNNING: u32 = 0;
/// Mutator is executing non-GC-allocating native/Rust code and may be pinned with [`SAFEPOINT_STW_HOLD`].
pub const SAFEPOINT_IN_NATIVE: u32 = 1;
/// Mutator is parked at a safepoint waiting for the active STW cycle to finish.
pub const SAFEPOINT_AT_SAFEPOINT: u32 = 2;
/// Mutator is idle/sleeping and may be pinned with [`SAFEPOINT_STW_HOLD`] without waking.
pub const SAFEPOINT_IDLE: u32 = 3;
/// Hold bit OR'd into `IN_NATIVE` or `IDLE` by the STW coordinator.
pub const SAFEPOINT_STW_HOLD: u32 = 1 << 3;

/// Statistics passed to [`OnGcCompleteHook`] and returned in [`CollectReport`].
#[derive(Debug, Clone, Copy, Default)]
pub struct GcStats {
    pub collections: u64,
    pub minor_collections: u64,
    pub major_collections: u64,
    pub is_major: bool,
    pub live_bytes: usize,
    pub heap_size: usize,
    pub promoted_bytes: usize,
    pub old_live_bytes: usize,
    pub old_committed_bytes: usize,
    pub large_object_live_bytes: usize,
    pub dirty_cards_scanned: usize,
    pub defrag_blocks_evacuated: usize,
    pub freed_droppable_count: usize,
    pub revived_cleanup_count: usize,
    pub pause_ns: u64,
}

/// Optional callback invoked **after** resuming the world from Stop-The-World GC.
pub type OnGcCompleteHook = fn(start_ticks: u64, end_ticks: u64, stats: GcStats);

/// Lock-free, zero-allocation post-STW notification invoked when GC revives
/// one or more `baml.Cleanup` instances into [`Heap::finalizer_queue`].
pub type OnFinalizersEnqueuedFn = fn(*const c_void);

/// Extension state embedded inline at offset `+48` of [`Mutator<Ext>`]
/// immediately after [`MutatorHeader`].
///
/// Runtime and scheduler layers store fixed `#[repr(C)]` per-worker fields
/// (globals cache, exception slots, active task pointer, scheduler SP, etc.)
/// inside `Ext` so compiled code accesses both GC fast-path fields (`+0..+48`)
/// and runtime fields (`+48..`) off one pinned register with zero indirection.
pub trait MutatorExt: Send + 'static {
    /// Traces any GC-managed [`Value`] or heap-pointer fields stored inside `self`.
    fn visit_roots(&mut self, _visitor: &mut dyn RootVisitor) {}
}

impl MutatorExt for () {}

/// Result of [`Mutator::collect`].
#[derive(Debug, Default)]
pub struct CollectReport {
    /// `true` if this mutator executed the STW collection; `false` if a peer won
    /// the STW race and ran it while this mutator waited at a safepoint.
    pub ran_collection: bool,
    /// Collection statistics (zeroed when `ran_collection == false`).
    pub stats: GcStats,
}

/// Minimal 48-byte `#[repr(C, align(16))]` GC fast-path prefix embedded at
/// offset 0 of every [`Mutator`] (fits inside a single 64-byte cache line!).
///
/// Contains ONLY the hot fields touched directly by compiled fast paths:
/// - `tlab_bump` (+0): next free byte in the mutator's private Nursery TLAB
/// - `tlab_limit` (+8): exclusive end of the mutator's private Nursery TLAB
/// - `stack_limit` (+16): active fiber stack-overflow limit, or `usize::MAX` when STW is active
/// - `anchor_head` (+24): head of active C->BAML [`AnchorSegment`] linked list
/// - `card_table_bias` (+32): biased 512B card-table base (`card = bias + (slot >> 9)`)
/// - `_reserved` (+40): reserved for future concurrent-marking flags (keeps 16B alignment)
#[repr(C, align(16))]
#[expect(clippy::pub_underscore_fields)]
pub struct MutatorHeader {
    pub tlab_bump: AbiMutPtr<u8>,
    pub tlab_limit: AbiMutPtr<u8>,
    pub stack_limit: AbiAtomicUsize,
    pub anchor_head: AbiMutPtr<AnchorSegment>,
    pub card_table_bias: AbiMutPtr<u8>,
    pub _reserved: u64,
}

pub const MUTATOR_TLAB_BUMP_OFFSET: usize = offset_of!(MutatorHeader, tlab_bump);
pub const MUTATOR_TLAB_LIMIT_OFFSET: usize = offset_of!(MutatorHeader, tlab_limit);
pub const MUTATOR_STACK_LIMIT_OFFSET: usize = offset_of!(MutatorHeader, stack_limit);
pub const MUTATOR_ANCHOR_HEAD_OFFSET: usize = offset_of!(MutatorHeader, anchor_head);
pub const MUTATOR_CARD_TABLE_BIAS_OFFSET: usize = offset_of!(MutatorHeader, card_table_bias);
pub const MUTATOR_HEADER_SIZE: usize = size_of::<MutatorHeader>();

const _: () = assert!(MUTATOR_TLAB_BUMP_OFFSET == 0);
const _: () = assert!(MUTATOR_TLAB_LIMIT_OFFSET == 8);
const _: () = assert!(MUTATOR_STACK_LIMIT_OFFSET == 16);
const _: () = assert!(MUTATOR_ANCHOR_HEAD_OFFSET == 24);
// SYNC: `baml_native_rt::__glue::CARD_TABLE_BIAS_OFFSET` mirrors `+32` (asserted in `bex2_runtime/tests/runtime_tests.rs`).
const _: () = assert!(MUTATOR_CARD_TABLE_BIAS_OFFSET == 32);
const _: () = assert!(MUTATOR_HEADER_SIZE == 48);
const _: () = assert!(align_of::<MutatorHeader>() == 16);

/// Type-erased handle to a live [`Mutator<Ext>`] registered with [`SafepointCoordinator`].
#[derive(Clone, Copy)]
struct RegisteredMutator {
    identity: *mut u8,
    header: *mut MutatorHeader,
    saved_stack_limit: *mut usize,
    tlab_size: *mut usize,
    safepoint_state: *const AtomicU32,
    root_values: *mut Vec<Value>,
    external_roots: *const Vec<usize>,
    local_droppables: *mut Vec<ThinPtr<Object>>,
    ext_ptr: *mut c_void,
    ext_type_id: TypeId,
    visit_ext_roots: unsafe fn(*mut c_void, &mut dyn RootVisitor),
}
unsafe impl Send for RegisteredMutator {}
unsafe impl Sync for RegisteredMutator {}

unsafe fn visit_ext_roots_erased<Ext: MutatorExt>(
    ext_ptr: *mut c_void,
    visitor: &mut dyn RootVisitor,
) {
    let ext = unsafe { &mut *ext_ptr.cast::<Ext>() };
    ext.visit_roots(visitor);
}

struct StwState {
    active: bool,
    epoch: u64,
    next_mutator_id: u32,
    mutators: Vec<RegisteredMutator>,
    stack_maps: StackMaps,
    extra_visitors: Vec<(ExtraRootVisitorFn, usize)>,
    extra_stack_map_visitors: Vec<(ExtraStackMapRootVisitorFn, usize)>,
    extra_weak_visitors: Vec<(ExtraWeakRootVisitorFn, usize)>,
    on_gc_complete: Option<OnGcCompleteHook>,
    on_finalizers_enqueued: Option<(OnFinalizersEnqueuedFn, usize)>,
}

/// Coordinates Stop-The-World GC safepoint handshakes across all active [`Mutator`]s.
///
/// Protocol:
/// - `RUNNING (0)`: executing managed code; coordinator poisons
///   `safepoint_flag = u64::MAX` and waits on `all_stopped_cv` until the peer
///   reaches `AT_SAFEPOINT`.
/// - `IN_NATIVE (1)` / `IDLE (3)`: coordinator pins via CAS `s -> s | STW_HOLD`
///   without waking sleeping mutators. Peers returning to `RUNNING` observe
///   `STW_HOLD` on CAS failure and park on `stw_done_cv`.
/// - `AT_SAFEPOINT (2)`: peer is parked on `stw_done_cv` with exact roots/anchors.
pub struct SafepointCoordinator {
    /// Fast-path atomic flag checked by mutators at safepoints and allocation paths.
    stw_requested: AtomicBool,
    /// Serializes STW initiation, mutator registration, and condition-variable waits.
    state_lock: Mutex<StwState>,
    /// Signaled whenever a peer transitions to `AT_SAFEPOINT`, `IN_NATIVE`, or `IDLE`.
    all_stopped_cv: Condvar,
    /// Broadcast when the STW coordinator finishes GC and resumes the world.
    stw_done_cv: Condvar,
}

impl SafepointCoordinator {
    /// Creates a new safepoint coordinator with empty stack maps and no mutators.
    pub fn new() -> Self {
        Self::with_stack_maps(StackMaps::empty())
    }

    /// Creates a new safepoint coordinator preloaded with decoded [`StackMaps`].
    pub fn with_stack_maps(stack_maps: StackMaps) -> Self {
        Self {
            stw_requested: AtomicBool::new(false),
            state_lock: Mutex::new(StwState {
                active: false,
                epoch: 0,
                next_mutator_id: 0,
                mutators: Vec::new(),
                stack_maps,
                extra_visitors: Vec::new(),
                extra_stack_map_visitors: Vec::new(),
                extra_weak_visitors: Vec::new(),
                on_gc_complete: None,
                on_finalizers_enqueued: None,
            }),
            all_stopped_cv: Condvar::new(),
            stw_done_cv: Condvar::new(),
        }
    }

    /// Returns `true` if a Stop-The-World GC has been requested or is in progress.
    #[inline]
    pub fn is_stw_requested(&self) -> bool {
        self.stw_requested.load(Ordering::Acquire)
    }

    /// Replaces the GC [`StackMaps`] table (waiting if an STW cycle is active).
    pub fn set_stack_maps(&self, stack_maps: StackMaps) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.stack_maps = stack_maps;
    }

    /// Merges additional GC [`StackMaps`] entries (e.g. from a dynamically
    /// grafted native scion) into the active table.
    ///
    /// If `caller` is currently `SAFEPOINT_RUNNING` while another worker is
    /// requesting an STW cycle, parks `caller` at `SAFEPOINT_AT_SAFEPOINT` and
    /// notifies the STW coordinator before waiting so it cannot deadlock.
    ///
    /// # Panics
    /// Panics if `caller` is not registered with `self`.
    pub fn add_stack_maps<Ext: MutatorExt>(&self, caller: &mut Mutator<Ext>, extra: &StackMaps) {
        assert!(
            ptr::eq(Arc::as_ptr(&caller.safepoint), self),
            "add_stack_maps called with a mutator registered on a different SafepointCoordinator"
        );
        if extra.site_count() == 0 {
            return;
        }
        let mut guard = self.state_lock.lock().unwrap();
        let prev = caller.safepoint_state.load(Ordering::Acquire);
        let mut parked = false;
        while guard.active {
            if prev == SAFEPOINT_RUNNING {
                caller
                    .safepoint_state
                    .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
                parked = true;
                self.all_stopped_cv.notify_all();
            }
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        if parked {
            caller.restore_stack_limit();
            caller
                .safepoint_state
                .store(SAFEPOINT_RUNNING, Ordering::Release);
        }
        guard.stack_maps.merge(extra);
    }

    /// Installs an optional post-GC completion hook invoked after the world resumes.
    pub fn set_on_gc_complete(&self, hook: Option<OnGcCompleteHook>) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.on_gc_complete = hook;
    }

    /// Registers (or clears) the lock-free post-STW notification invoked when GC
    /// pushes revived cleanup instances onto [`Heap::finalizer_queue`].
    ///
    /// # Safety
    /// `context` must remain valid until cleared via [`Self::clear_on_finalizers_enqueued`]
    /// or `set_on_finalizers_enqueued(None)`.
    pub unsafe fn set_on_finalizers_enqueued(
        &self,
        hook: Option<(OnFinalizersEnqueuedFn, *const c_void)>,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.on_finalizers_enqueued = hook.map(|(f, ctx)| (f, ctx as usize));
    }

    /// Clears the post-STW finalizer notification if it currently matches `context`.
    pub fn clear_on_finalizers_enqueued(&self, context: *const c_void) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        if let Some((_, ctx)) = guard.on_finalizers_enqueued
            && ctx == context as usize
        {
            guard.on_finalizers_enqueued = None;
        }
    }

    /// Replaces all extra root visitors with an optional single visitor.
    ///
    /// # Safety
    /// `context` must remain valid for as long as the visitor stays registered.
    pub unsafe fn set_extra_root_visitor(
        &self,
        visitor: Option<(ExtraRootVisitorFn, *const c_void)>,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.extra_visitors.clear();
        if let Some((f, ctx)) = visitor {
            guard.extra_visitors.push((f, ctx as usize));
        }
    }

    /// Appends an extra root visitor invoked during every Stop-The-World GC
    /// (e.g., suspended scheduler tasks or runtime globals).
    ///
    /// # Safety
    /// `context` must remain valid until unregistered via [`Self::remove_extra_root_visitor`]
    /// or [`Self::clear_extra_root_visitors`].
    pub unsafe fn add_extra_root_visitor(
        &self,
        visitor: ExtraRootVisitorFn,
        context: *const c_void,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.extra_visitors.push((visitor, context as usize));
    }

    /// Removes a previously added extra root visitor matching `(visitor, context)`.
    pub fn remove_extra_root_visitor(&self, visitor: ExtraRootVisitorFn, context: *const c_void) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        let target = context as usize;
        guard
            .extra_visitors
            .retain(|&(f, ctx)| !(f as usize == visitor as usize && ctx == target));
    }

    /// Appends an extra root visitor invoked during every Stop-The-World GC
    /// with the coordinator's current [`StackMaps`] table (including dynamically
    /// grafted native scion stack maps).
    ///
    /// # Safety
    /// `context` must remain valid until unregistered via
    /// [`Self::remove_extra_stack_map_root_visitor`] or [`Self::clear_extra_root_visitors`].
    pub unsafe fn add_extra_stack_map_root_visitor(
        &self,
        visitor: ExtraStackMapRootVisitorFn,
        context: *const c_void,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard
            .extra_stack_map_visitors
            .push((visitor, context as usize));
    }

    /// Removes a previously added stack-map extra root visitor matching `(visitor, context)`.
    pub fn remove_extra_stack_map_root_visitor(
        &self,
        visitor: ExtraStackMapRootVisitorFn,
        context: *const c_void,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        let target = context as usize;
        guard
            .extra_stack_map_visitors
            .retain(|&(f, ctx)| !(f as usize == visitor as usize && ctx == target));
    }

    /// Appends an extra weak root visitor invoked during every Stop-The-World GC
    /// after strong tracing/evacuation completes.
    ///
    /// # Safety
    /// `context` must remain valid until unregistered via
    /// [`Self::remove_extra_weak_root_visitor`] or [`Self::clear_extra_root_visitors`].
    pub unsafe fn add_extra_weak_root_visitor(
        &self,
        visitor: ExtraWeakRootVisitorFn,
        context: *const c_void,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.extra_weak_visitors.push((visitor, context as usize));
    }

    /// Removes a previously added weak root visitor matching `(visitor, context)`.
    pub fn remove_extra_weak_root_visitor(
        &self,
        visitor: ExtraWeakRootVisitorFn,
        context: *const c_void,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        let target = context as usize;
        guard
            .extra_weak_visitors
            .retain(|&(f, ctx)| !(f as usize == visitor as usize && ctx == target));
    }

    /// Removes all registered extra root visitors (strong, stack-map, and weak).
    pub fn clear_extra_root_visitors(&self) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.extra_visitors.clear();
        guard.extra_stack_map_visitors.clear();
        guard.extra_weak_visitors.clear();
    }

    /// Refreshes every registered mutator's cached `card_table_bias` after a
    /// dynamic card-table resize (no-op on fixed-VA native targets).
    #[inline]
    pub(crate) fn sync_all_card_table_biases(&self, cards: &crate::card_table::CardTable) {
        if !crate::card_table::CardTable::NEEDS_BIAS_SYNC {
            return;
        }
        let guard = self.state_lock.lock().unwrap();
        for m in &guard.mutators {
            // SAFETY: registered mutator headers remain valid while `state_lock`
            // is held (unregistration acquires `state_lock`).
            unsafe {
                cards.sync_bias(&mut (*m.header).card_table_bias);
            }
        }
    }

    /// Registers a [`Mutator<Ext>`] entry (waiting if an STW cycle is active)
    /// and returns `(mutator_id, total_mutators)`.
    fn register_mutator(&self, entry: RegisteredMutator) -> (u32, usize) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        let id = guard.next_mutator_id;
        guard.next_mutator_id = guard.next_mutator_id.wrapping_add(1);
        guard.mutators.push(entry);
        (id, guard.mutators.len())
    }

    /// Unregisters a [`Mutator<Ext>`] cleanly (participating as `AT_SAFEPOINT`
    /// if an STW cycle is active so the coordinator is never blocked) and flushes
    /// any remaining mutator-local droppable objects into `heap` atomically before
    /// detaching from the coordinator.
    fn unregister_mutator(
        &self,
        identity: *mut u8,
        safepoint_state: &AtomicU32,
        heap: &Heap,
        local_droppables: &mut Vec<ThinPtr<Object>>,
    ) {
        let mut guard = match self.state_lock.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                let mut g = poisoned.into_inner();
                if !local_droppables.is_empty() {
                    heap.extend_droppables(local_droppables.drain(..));
                }
                g.mutators.retain(|m| m.identity != identity);
                return;
            }
        };
        while guard.active {
            safepoint_state.store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
            self.all_stopped_cv.notify_all();
            guard = match self.stw_done_cv.wait(guard) {
                Ok(g) => g,
                Err(poisoned) => {
                    let mut g = poisoned.into_inner();
                    if !local_droppables.is_empty() {
                        heap.extend_droppables(local_droppables.drain(..));
                    }
                    g.mutators.retain(|m| m.identity != identity);
                    return;
                }
            };
        }
        if !local_droppables.is_empty() {
            heap.extend_droppables(local_droppables.drain(..));
        }
        guard.mutators.retain(|m| m.identity != identity);
    }

    /// Parks `mutator` at a safepoint until any active STW cycle finishes.
    pub fn enter_safepoint_slow<Ext: MutatorExt>(&self, mutator: &mut Mutator<Ext>) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            mutator
                .safepoint_state
                .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
            self.all_stopped_cv.notify_all();
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        mutator.restore_stack_limit();
        mutator
            .safepoint_state
            .store(SAFEPOINT_RUNNING, Ordering::Release);
    }

    /// Transitions `mutator` from `RUNNING` to `IN_NATIVE`.
    pub fn enter_native<Ext: MutatorExt>(&self, mutator: &mut Mutator<Ext>) {
        mutator
            .safepoint_state
            .store(SAFEPOINT_IN_NATIVE, Ordering::SeqCst);
        if self.stw_requested.load(Ordering::SeqCst) {
            let _guard = self.state_lock.lock().unwrap();
            self.all_stopped_cv.notify_all();
        }
    }

    /// Transitions `mutator` from `IN_NATIVE` back to `RUNNING`, blocking until
    /// STW finishes if the coordinator pinned it with `STW_HOLD`.
    pub fn exit_native<Ext: MutatorExt>(&self, mutator: &mut Mutator<Ext>) {
        if mutator
            .safepoint_state
            .compare_exchange(
                SAFEPOINT_IN_NATIVE,
                SAFEPOINT_RUNNING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return;
        }
        self.enter_safepoint_slow(mutator);
    }

    /// Runs `f` while temporarily transitioning `mutator` from `RUNNING` to
    /// `IN_NATIVE` (if `mutator` belongs to `self` and is currently `RUNNING`).
    ///
    /// This prevents Stop-The-World GC deadlocks when a `RUNNING` worker thread
    /// must wait on `state_lock` / `stw_done_cv` (for example, when registering
    /// or dropping an extra GC root visitor) while `&mut Mutator` is held
    /// higher on the same thread's call stack.
    ///
    /// # Safety
    /// Must be called on the OS thread that exclusively owns `mutator`.
    pub unsafe fn with_running_mutator_in_native<Ext: MutatorExt, R>(
        &self,
        mutator: &Mutator<Ext>,
        f: impl FnOnce() -> R,
    ) -> R {
        struct ExitNativeGuard<'a, Ext: MutatorExt> {
            sp: &'a SafepointCoordinator,
            mutator: &'a Mutator<Ext>,
        }
        impl<Ext: MutatorExt> Drop for ExitNativeGuard<'_, Ext> {
            fn drop(&mut self) {
                if self
                    .mutator
                    .safepoint_state
                    .compare_exchange(
                        SAFEPOINT_IN_NATIVE,
                        SAFEPOINT_RUNNING,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_err()
                {
                    let mut guard = self.sp.state_lock.lock().unwrap();
                    while guard.active {
                        self.mutator
                            .safepoint_state
                            .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
                        self.sp.all_stopped_cv.notify_all();
                        guard = self.sp.stw_done_cv.wait(guard).unwrap();
                    }
                    self.mutator.restore_stack_limit();
                    self.mutator
                        .safepoint_state
                        .store(SAFEPOINT_RUNNING, Ordering::Release);
                }
            }
        }
        if !ptr::eq(Arc::as_ptr(&mutator.safepoint), self)
            || mutator
                .safepoint_state
                .compare_exchange(
                    SAFEPOINT_RUNNING,
                    SAFEPOINT_IN_NATIVE,
                    Ordering::SeqCst,
                    Ordering::Acquire,
                )
                .is_err()
        {
            return f();
        }
        if self.stw_requested.load(Ordering::SeqCst) {
            let _guard = self.state_lock.lock().unwrap();
            self.all_stopped_cv.notify_all();
        }
        let _exit = ExitNativeGuard { sp: self, mutator };
        f()
    }

    /// Transitions `mutator` from `RUNNING` to `IDLE` (e.g., before sleeping).
    pub fn enter_idle<Ext: MutatorExt>(&self, mutator: &mut Mutator<Ext>) {
        mutator
            .safepoint_state
            .store(SAFEPOINT_IDLE, Ordering::SeqCst);
        if self.stw_requested.load(Ordering::SeqCst) {
            let _guard = self.state_lock.lock().unwrap();
            self.all_stopped_cv.notify_all();
        }
    }

    /// Transitions `mutator` from `IDLE` back to `RUNNING`, blocking until STW
    /// finishes if pinned with `STW_HOLD`.
    pub fn exit_idle<Ext: MutatorExt>(&self, mutator: &mut Mutator<Ext>) {
        if mutator
            .safepoint_state
            .compare_exchange(
                SAFEPOINT_IDLE,
                SAFEPOINT_RUNNING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return;
        }
        self.enter_safepoint_slow(mutator);
    }

    /// General-purpose Stop-The-World primitive (for future hot-swapping, code
    /// grafting, heap snapshots, and exclusive VM operations).
    ///
    /// Parks or pins all peer mutators, invokes `op(&mut stw_guard)` while the
    /// world is stopped, then unpoisons and resumes all peers.
    pub fn with_stop_the_world<Ext: MutatorExt, R>(
        &self,
        initiator: &mut Mutator<Ext>,
        op: impl FnOnce(&mut StwGuard<'_>) -> R,
    ) -> Option<R> {
        self.with_stop_the_world_raw(initiator, |stw, _mutators| op(stw))
    }

    /// Like [`Self::with_stop_the_world`], additionally exposing every registered
    /// mutator whose extension type matches `Ext` (`&mut Ext`) while the world
    /// is stopped. Registered mutators with other extension types (such as
    /// `Mutator<()>`) are still parked/pinned for STW, but are skipped rather
    /// than cast to `Ext`.
    ///
    /// # Safety
    /// No peer mutator of type `Mutator<Ext>` parked in `IN_NATIVE` or `IDLE`
    /// may concurrently access its own `ext` fields while this STW callback runs.
    pub unsafe fn with_stop_the_world_mutators<Ext: MutatorExt, R>(
        &self,
        initiator: &mut Mutator<Ext>,
        op: impl FnOnce(&mut StwGuard<'_>, &mut [&mut Ext]) -> R,
    ) -> Option<R> {
        let target_type = TypeId::of::<Ext>();
        self.with_stop_the_world_raw(initiator, |stw, mutators| {
            // SAFETY: only mutators registered with `TypeId::of::<Ext>()` are
            // cast to `&mut Ext`, all mutators are parked/pinned under STW, and
            // the caller guarantees parked `IN_NATIVE`/`IDLE` peers do not
            // concurrently access their `ext` fields.
            let mut exts: Vec<&mut Ext> = mutators
                .iter()
                .filter(|m| m.ext_type_id == target_type)
                .map(|m| unsafe { &mut *m.ext_ptr.cast::<Ext>() })
                .collect();
            op(stw, &mut exts)
        })
    }

    /// Untyped STW core shared by [`Self::with_stop_the_world`] and
    /// [`Self::with_stop_the_world_mutators`] so the safe wrapper never casts
    /// registered mutator extension pointers.
    fn with_stop_the_world_raw<Ext: MutatorExt, R>(
        &self,
        initiator: &mut Mutator<Ext>,
        op: impl FnOnce(&mut StwGuard<'_>, &[RegisteredMutator]) -> R,
    ) -> Option<R> {
        assert!(
            ptr::eq(Arc::as_ptr(&initiator.safepoint), self),
            "with_stop_the_world called with a mutator registered on a different SafepointCoordinator"
        );
        let initiator_id = ptr::from_mut(initiator).cast::<u8>();
        let mut guard = self.state_lock.lock().unwrap();
        if guard.active {
            while guard.active {
                initiator
                    .safepoint_state
                    .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
                self.all_stopped_cv.notify_all();
                guard = self.stw_done_cv.wait(guard).unwrap();
            }
            initiator.restore_stack_limit();
            initiator
                .safepoint_state
                .store(SAFEPOINT_RUNNING, Ordering::Release);
            return None;
        }

        guard.active = true;
        self.stw_requested.store(true, Ordering::SeqCst);
        for peer in &guard.mutators {
            if peer.identity != initiator_id {
                unsafe {
                    (*peer.header)
                        .stack_limit
                        .store(usize::MAX, Ordering::SeqCst);
                }
            }
        }
        loop {
            let mut all_stopped = true;
            for peer in &guard.mutators {
                if peer.identity == initiator_id {
                    continue;
                }
                let state_atom = unsafe { &*peer.safepoint_state };
                loop {
                    let s = state_atom.load(Ordering::SeqCst);
                    if s == SAFEPOINT_AT_SAFEPOINT || (s & SAFEPOINT_STW_HOLD) != 0 {
                        break;
                    }
                    if s == SAFEPOINT_IN_NATIVE || s == SAFEPOINT_IDLE {
                        if state_atom
                            .compare_exchange_weak(
                                s,
                                s | SAFEPOINT_STW_HOLD,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            break;
                        }
                        continue;
                    }
                    all_stopped = false;
                    break;
                }
            }
            if all_stopped {
                break;
            }
            guard = self.all_stopped_cv.wait(guard).unwrap();
        }

        let mut stw = unsafe { StwGuard::new() };
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            op(&mut stw, &guard.mutators)
        }));

        for m in &guard.mutators {
            unsafe {
                (*m.header)
                    .stack_limit
                    .store(*m.saved_stack_limit, Ordering::Release);
            }
        }
        self.stw_requested.store(false, Ordering::Release);
        guard.active = false;
        guard.epoch = guard.epoch.wrapping_add(1);
        for m in &guard.mutators {
            if m.identity != initiator_id {
                unsafe {
                    let state_atom = &*m.safepoint_state;
                    let cur = state_atom.load(Ordering::Acquire);
                    if (cur & SAFEPOINT_STW_HOLD) != 0 {
                        state_atom.fetch_and(!SAFEPOINT_STW_HOLD, Ordering::AcqRel);
                    }
                }
            }
        }
        initiator
            .safepoint_state
            .store(SAFEPOINT_RUNNING, Ordering::Release);
        self.stw_done_cv.notify_all();
        drop(guard);
        match res {
            Ok(value) => Some(value),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    /// Initiates a Stop-The-World GC on behalf of `initiator`, or joins an
    /// already-active STW cycle as a safepointed peer.
    ///
    /// Returns `Some(...)` if `initiator` executed the collection (AFTER world
    /// resume), or `None` if a peer already ran it.
    #[allow(clippy::type_complexity)]
    fn request_stop_the_world<Ext: MutatorExt>(
        &self,
        heap: &Heap,
        initiator: *mut Mutator<Ext>,
        needed: usize,
        mode: GcMode,
    ) -> Option<(
        CollectOutcome,
        GcStats,
        u64,
        u64,
        Option<OnGcCompleteHook>,
        Option<(OnFinalizersEnqueuedFn, usize)>,
    )> {
        let initiator_id = initiator.cast::<u8>();
        let mut guard = self.state_lock.lock().unwrap();

        // If another mutator already won the STW race, park at safepoint and let it finish.
        if guard.active {
            while guard.active {
                unsafe {
                    (*initiator)
                        .safepoint_state
                        .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
                }
                self.all_stopped_cv.notify_all();
                guard = self.stw_done_cv.wait(guard).unwrap();
            }
            unsafe {
                (*initiator).restore_stack_limit();
                (*initiator)
                    .safepoint_state
                    .store(SAFEPOINT_RUNNING, Ordering::Release);
            }
            return None;
        }

        // We are the STW coordinator for this epoch.
        let hook_clock = crate::clock::capture_clock();
        let start_ticks_opt = hook_clock.now();
        guard.active = true;
        self.stw_requested.store(true, Ordering::SeqCst);

        // 1. Poison every peer's `stack_limit = usize::MAX` so compiled prologues
        // and loop backedges trap into the safepoint slow path.
        for peer in &guard.mutators {
            if peer.identity != initiator_id {
                unsafe {
                    (*peer.header)
                        .stack_limit
                        .store(usize::MAX, Ordering::SeqCst);
                }
            }
        }

        // 2. Pin `IDLE` / `IN_NATIVE` peers via CAS `s -> s | STW_HOLD` and wait
        // for all `RUNNING` peers to reach `AT_SAFEPOINT`.
        loop {
            let mut all_stopped = true;
            for peer in &guard.mutators {
                if peer.identity == initiator_id {
                    continue;
                }
                let state_atom = unsafe { &*peer.safepoint_state };
                loop {
                    let s = state_atom.load(Ordering::SeqCst);
                    if s == SAFEPOINT_AT_SAFEPOINT || (s & SAFEPOINT_STW_HOLD) != 0 {
                        break;
                    }
                    if s == SAFEPOINT_IN_NATIVE || s == SAFEPOINT_IDLE {
                        if state_atom
                            .compare_exchange_weak(
                                s,
                                s | SAFEPOINT_STW_HOLD,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            break;
                        }
                        continue;
                    }
                    // Peer is still in RUNNING — wait for it.
                    all_stopped = false;
                    break;
                }
            }
            if all_stopped {
                break;
            }
            guard = self.all_stopped_cv.wait(guard).unwrap();
        }

        // 3. ALL mutators are stopped or pinned! Build root sets and run Cheney GC.
        let mutator_roots: Vec<MutatorRootSet> = guard
            .mutators
            .iter()
            .map(|m| unsafe {
                MutatorRootSet {
                    anchor_head: (*m.header).anchor_head.get().cast_const(),
                    root_values_ptr: (*m.root_values).as_mut_ptr(),
                    root_values_len: (*m.root_values).len(),
                    external_roots_ptr: (*m.external_roots).as_ptr(),
                    external_roots_len: (*m.external_roots).len(),
                    local_droppables: m.local_droppables,
                    ext_ptr: m.ext_ptr,
                    visit_ext_roots: Some(m.visit_ext_roots),
                }
            })
            .collect();

        let extra_visitors: Vec<(ExtraRootVisitorFn, *const c_void)> = guard
            .extra_visitors
            .iter()
            .map(|&(f, ctx)| (f, ctx as *const c_void))
            .collect();
        let extra_stack_map_visitors: Vec<(ExtraStackMapRootVisitorFn, *const c_void)> = guard
            .extra_stack_map_visitors
            .iter()
            .map(|&(f, ctx)| (f, ctx as *const c_void))
            .collect();
        let extra_weak_visitors: Vec<(ExtraWeakRootVisitorFn, *const c_void)> = guard
            .extra_weak_visitors
            .iter()
            .map(|&(f, ctx)| (f, ctx as *const c_void))
            .collect();

        let stw_roots = StopTheWorldRoots {
            stack_maps: &guard.stack_maps,
            mutators: &mutator_roots,
            extra_visitors: &extra_visitors,
            extra_stack_map_visitors: &extra_stack_map_visitors,
            extra_weak_visitors: &extra_weak_visitors,
        };

        let mut stw = unsafe { StwGuard::new() };
        let outcome = collect_stop_the_world_with_mode(heap, &mut stw, &stw_roots, needed, mode);

        // 4. Invalidate every mutator's private TLAB, update TLAB refill size,
        // and restore `stack_limit` BEFORE releasing peers.
        let num_mutators = guard.mutators.len().max(1);
        let new_space_size = heap.space_size();
        let new_tlab_size = compute_tlab_size(new_space_size, num_mutators);

        let card_table_bias = heap.card_table_bias();
        for m in &guard.mutators {
            unsafe {
                (*m.header).tlab_bump.set(ptr::null_mut());
                (*m.header).tlab_limit.set(ptr::null_mut());
                (*m.header).card_table_bias.set(card_table_bias);
                *m.tlab_size = new_tlab_size;
                (*m.header)
                    .stack_limit
                    .store(*m.saved_stack_limit, Ordering::Release);
            }
        }

        let stats = GcStats {
            collections: heap.collections(),
            minor_collections: heap.minor_collections(),
            major_collections: heap.major_collections(),
            is_major: outcome.is_major,
            live_bytes: outcome.live_bytes,
            heap_size: new_space_size,
            promoted_bytes: outcome.promoted_bytes,
            old_live_bytes: outcome.old_live_bytes,
            old_committed_bytes: outcome.old_committed_bytes,
            large_object_live_bytes: outcome.large_object_live_bytes,
            dirty_cards_scanned: outcome.dirty_cards_scanned,
            defrag_blocks_evacuated: outcome.defrag_blocks_evacuated,
            freed_droppable_count: outcome.freed_droppable_count(),
            revived_cleanup_count: outcome.revived_cleanup_count,
            pause_ns: outcome.pause_ns,
        };
        let hook = guard.on_gc_complete;
        let finalizers_hook = guard.on_finalizers_enqueued;
        let (start_ticks, end_ticks) = match (start_ticks_opt, hook_clock.now()) {
            (Some(s), Some(e)) => (s, e),
            _ => (0, 0),
        };

        // 5. Mark the STW epoch finished BEFORE releasing `STW_HOLD` on pinned
        // peers and BEFORE waking safepointed peers.
        self.stw_requested.store(false, Ordering::Release);
        guard.active = false;
        guard.epoch = guard.epoch.wrapping_add(1);
        for m in &guard.mutators {
            if m.identity != initiator_id {
                unsafe {
                    let state_atom = &*m.safepoint_state;
                    let cur = state_atom.load(Ordering::Acquire);
                    if (cur & SAFEPOINT_STW_HOLD) != 0 {
                        state_atom.fetch_and(!SAFEPOINT_STW_HOLD, Ordering::AcqRel);
                    }
                }
            }
        }
        unsafe {
            (*initiator)
                .safepoint_state
                .store(SAFEPOINT_RUNNING, Ordering::Release);
        }
        self.stw_done_cv.notify_all();
        drop(guard);

        Some((
            outcome,
            stats,
            start_ticks,
            end_ticks,
            hook,
            finalizers_hook,
        ))
    }
}

impl Default for SafepointCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-OS-thread mutator handle wrapping [`MutatorHeader`] at offset `+0`,
/// optional inline [`MutatorExt`] extension state at offset `+32`, private
/// TLAB allocation, explicit GC root stacks, and typed allocators for every
/// `bex2_heap_types` object layout.
///
/// Aligned to 128 bytes for Apple Silicon cache-line isolation across threads.
#[repr(C, align(128))]
pub struct Mutator<Ext: MutatorExt = ()> {
    /// Fixed 32-byte C-ABI GC fast-path prefix at offset 0.
    pub header: MutatorHeader,
    /// Inline runtime/scheduler extension fields starting at offset 32.
    pub ext: Ext,
    /// Saved non-poisoned `stack_limit` restored after STW unpoisoning.
    saved_stack_limit: usize,
    /// Current TLAB refill chunk size in bytes.
    tlab_size: usize,
    /// Unique mutator ID assigned on registration.
    id: u32,
    /// Atomic safepoint state (`RUNNING`, `IN_NATIVE`, `AT_SAFEPOINT`, `IDLE`, `| STW_HOLD`).
    safepoint_state: AtomicU32,
    /// Explicit LIFO [`Value`] root stack traced during Stop-The-World GC.
    root_values: Vec<Value>,
    /// External registered root slot addresses (`slot` or `slot | ROOT_IS_VALUE`).
    external_roots: Vec<usize>,
    /// Lock-free mutator-local buffer of newly allocated droppable semi-space objects
    /// drained during Stop-The-World GC (and flushed to `heap` on drop).
    local_droppables: Vec<ThinPtr<Object>>,
    /// Shared Cheney two-space heap.
    heap: Arc<Heap>,
    /// Shared Stop-The-World safepoint coordinator.
    safepoint: Arc<SafepointCoordinator>,
    /// Debug-only owner-thread tripwire: bound lazily on first mutator operation
    /// (or explicitly via [`Self::bind_current_thread`]) to catch cross-thread misuse.
    #[cfg(debug_assertions)]
    owner_thread: std::cell::Cell<Option<std::thread::ThreadId>>,
}

const _: () = assert!(offset_of!(Mutator<()>, header) == 0);
const _: () = assert!(offset_of!(Mutator<()>, ext) == 48);
const _: () = assert!(align_of::<Mutator<()>>() == 128);

/// RAII guard returned by [`Mutator::native_guard`] that transitions a mutator
/// into `IN_NATIVE` and back to `RUNNING` on drop (even on unwind).
pub struct NativeGuard<'a, Ext: MutatorExt = ()> {
    mutator: &'a mut Mutator<Ext>,
}

impl<Ext: MutatorExt> Drop for NativeGuard<'_, Ext> {
    fn drop(&mut self) {
        self.mutator.exit_native();
    }
}

/// RAII guard returned by [`Mutator::idle_guard`] that transitions a mutator
/// into `IDLE` and back to `RUNNING` on drop (even on unwind).
pub struct IdleGuard<'a, Ext: MutatorExt = ()> {
    mutator: &'a mut Mutator<Ext>,
}

impl<Ext: MutatorExt> Drop for IdleGuard<'_, Ext> {
    fn drop(&mut self) {
        self.mutator.exit_idle();
    }
}

impl Mutator<()> {
    /// Attaches a new [`Mutator<()>`] to an existing shared [`Heap`] and
    /// [`SafepointCoordinator`].
    pub fn new(heap: Arc<Heap>, safepoint: Arc<SafepointCoordinator>) -> Box<Self> {
        Self::with_ext(heap, safepoint, ())
    }

    /// Convenience constructor creating a standalone single-mutator [`Heap`] +
    /// [`SafepointCoordinator`] + [`Mutator<()>`] with the specified initial semi-space size.
    pub fn standalone(initial_heap_size: usize) -> Box<Self> {
        let heap = Arc::new(Heap::with_initial_size(initial_heap_size));
        let safepoint = Arc::new(SafepointCoordinator::new());
        Self::new(heap, safepoint)
    }
}

impl<Ext: MutatorExt> Mutator<Ext> {
    /// Attaches a new [`Mutator<Ext>`] with inline extension state `ext` to an
    /// existing shared [`Heap`] and [`SafepointCoordinator`].
    ///
    /// Returns a `Box<Mutator<Ext>>` with a stable heap address registered with
    /// `safepoint` (automatically unregistered on `Drop`).
    pub fn with_ext(heap: Arc<Heap>, safepoint: Arc<SafepointCoordinator>, ext: Ext) -> Box<Self> {
        let mut mutator = Box::new(Self::unregistered(heap, safepoint, ext));
        // SAFETY: the boxed mutator has a stable address for its whole lifetime.
        unsafe { Self::register(ptr::from_mut(mutator.as_mut())) };
        mutator
    }

    /// Like [`Self::with_ext`], but builds the mutator in place at `slot`
    /// instead of in a new box, for a mutator that lives in a `static`.
    ///
    /// # Safety
    /// `slot` must be valid for writes, aligned, and hold no live mutator. The
    /// mutator registers its address with `safepoint`, so it must not move
    /// afterwards; dropping it in place unregisters it.
    pub unsafe fn init_in_place(
        slot: *mut Self,
        heap: Arc<Heap>,
        safepoint: Arc<SafepointCoordinator>,
        ext: Ext,
    ) {
        // SAFETY: the caller guarantees `slot` is writable and does not move.
        unsafe {
            slot.write(Self::unregistered(heap, safepoint, ext));
            Self::register(slot);
        }
    }

    fn unregistered(heap: Arc<Heap>, safepoint: Arc<SafepointCoordinator>, ext: Ext) -> Self {
        let space_size = heap.space_size();
        let card_table_bias = heap.card_table_bias();
        Self {
            header: MutatorHeader {
                tlab_bump: AbiMutPtr::null(),
                tlab_limit: AbiMutPtr::null(),
                stack_limit: AbiAtomicUsize::new(0),
                anchor_head: AbiMutPtr::null(),
                card_table_bias: AbiMutPtr::new(card_table_bias),
                _reserved: 0,
            },
            ext,
            saved_stack_limit: 0,
            tlab_size: compute_tlab_size(space_size, 1),
            id: 0,
            safepoint_state: AtomicU32::new(SAFEPOINT_RUNNING),
            root_values: Vec::with_capacity(64),
            external_roots: Vec::new(),
            local_droppables: Vec::new(),
            heap,
            safepoint,
            #[cfg(debug_assertions)]
            owner_thread: std::cell::Cell::new(None),
        }
    }

    /// Registers the mutator at `raw` with its safepoint coordinator.
    ///
    /// # Safety
    /// `raw` points to a mutator built by [`Self::unregistered`] that stays at
    /// this address until it is dropped.
    unsafe fn register(raw: *mut Self) {
        let entry = unsafe {
            RegisteredMutator {
                identity: raw.cast::<u8>(),
                header: &raw mut (*raw).header,
                saved_stack_limit: &raw mut (*raw).saved_stack_limit,
                tlab_size: &raw mut (*raw).tlab_size,
                safepoint_state: &raw const (*raw).safepoint_state,
                root_values: &raw mut (*raw).root_values,
                external_roots: &raw const (*raw).external_roots,
                local_droppables: &raw mut (*raw).local_droppables,
                ext_ptr: (&raw mut (*raw).ext).cast::<c_void>(),
                ext_type_id: TypeId::of::<Ext>(),
                visit_ext_roots: visit_ext_roots_erased::<Ext>,
            }
        };
        // SAFETY: `raw` is a valid, pinned mutator.
        let mutator = unsafe { &mut *raw };
        let (mutator_id, num_mutators) = mutator.safepoint.register_mutator(entry);
        mutator.id = mutator_id;
        mutator.tlab_size = compute_tlab_size(mutator.heap.space_size(), num_mutators);
    }

    /// Explicitly binds this mutator's debug-only owner-thread tripwire to the
    /// calling OS thread (useful if a mutator is created on one thread and
    /// intentionally transferred to a dedicated worker thread).
    #[inline]
    pub fn bind_current_thread(&self) {
        #[cfg(debug_assertions)]
        self.owner_thread.set(Some(std::thread::current().id()));
    }

    /// Debug-only tripwire verifying this mutator is accessed from its owner OS thread.
    #[inline]
    pub fn debug_assert_owner_thread(&self) {
        #[cfg(debug_assertions)]
        {
            let cur = std::thread::current().id();
            match self.owner_thread.get() {
                Some(owner) => debug_assert_eq!(
                    owner, cur,
                    "Mutator #{} accessed from non-owner thread {cur:?} (bound to {owner:?})",
                    self.id
                ),
                None => self.owner_thread.set(Some(cur)),
            }
        }
    }

    /// Returns a zero-cost compile-time [`NoGc`] proof witnessing that no GC,
    /// allocation, or safepoint can run on this mutator for the returned borrow.
    #[inline]
    pub fn no_gc(&self) -> NoGc<'_> {
        // SAFETY: `&self` statically prevents calling any `&mut self` allocating
        // or safepoint-polling method while the proof is alive.
        unsafe { NoGc::new() }
    }

    /// Returns the shared [`Heap`].
    #[inline]
    pub fn heap(&self) -> &Arc<Heap> {
        &self.heap
    }

    /// Returns `true` if this mutator is currently in `SAFEPOINT_IN_NATIVE` or `SAFEPOINT_IDLE`
    /// (i.e., will not block a STW GC cycle).
    #[inline]
    pub fn is_in_native_or_idle(&self) -> bool {
        let s = self.safepoint_state.load(Ordering::Acquire);
        s == SAFEPOINT_IN_NATIVE || s == SAFEPOINT_IDLE
    }

    /// Returns the shared [`SafepointCoordinator`].
    #[inline]
    pub fn safepoint(&self) -> &Arc<SafepointCoordinator> {
        &self.safepoint
    }

    /// Returns the heap's permanently-live [`Sentinels`].
    #[inline]
    pub fn sentinels(&self) -> &Sentinels {
        self.heap.sentinels()
    }

    /// Returns this mutator's unique registration ID.
    #[inline]
    pub fn mutator_id(&self) -> u32 {
        self.id
    }

    /// Returns a reference to this mutator's [`MutatorHeader::stack_limit`].
    #[inline]
    pub fn stack_limit(&self) -> &AtomicUsize {
        &self.header.stack_limit
    }

    /// Returns the saved (non-poisoned) fiber stack-limit pointer.
    #[inline]
    pub fn saved_stack_limit(&self) -> *mut u8 {
        self.saved_stack_limit as *mut u8
    }

    /// Updates the logical (non-poisoned) fiber stack-overflow limit using
    /// Dekker `SeqCst` ordering so an in-flight STW poison (`usize::MAX`)
    /// can never be lost.
    #[inline]
    pub fn set_stack_limit(&mut self, limit: *mut u8) {
        let raw = limit as usize;
        self.saved_stack_limit = raw;
        self.header.stack_limit.store(raw, Ordering::SeqCst);
        if self.safepoint.stw_requested.load(Ordering::SeqCst) {
            self.header.stack_limit.store(usize::MAX, Ordering::SeqCst);
        }
    }

    /// Restores `header.stack_limit` from `saved_stack_limit`.
    #[inline]
    pub fn restore_stack_limit(&self) {
        self.header
            .stack_limit
            .store(self.saved_stack_limit, Ordering::Release);
    }

    /// Fast-path safepoint poll (1 atomic load when no STW GC is requested).
    #[inline]
    pub fn poll_safepoint(&mut self) {
        if self.safepoint.is_stw_requested() {
            let sp = Arc::clone(&self.safepoint);
            sp.enter_safepoint_slow(self);
        }
    }

    /// Transitions this mutator into `IN_NATIVE` state.
    #[inline]
    pub fn enter_native(&mut self) {
        let sp = Arc::clone(&self.safepoint);
        sp.enter_native(self);
    }

    /// Transitions this mutator from `IN_NATIVE` back to `RUNNING`.
    #[inline]
    pub fn exit_native(&mut self) {
        let sp = Arc::clone(&self.safepoint);
        sp.exit_native(self);
    }

    /// Returns an RAII [`NativeGuard`] that keeps this mutator in `IN_NATIVE`
    /// until dropped.
    #[inline]
    pub fn native_guard(&mut self) -> NativeGuard<'_, Ext> {
        self.enter_native();
        NativeGuard { mutator: self }
    }

    /// Runs `f` while this mutator is in `IN_NATIVE` state (panic-safe).
    #[inline]
    pub fn in_native<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let _guard = self.native_guard();
        f()
    }

    /// Transitions this mutator into `IDLE` state.
    #[inline]
    pub fn enter_idle(&mut self) {
        let sp = Arc::clone(&self.safepoint);
        sp.enter_idle(self);
    }

    /// Transitions this mutator from `IDLE` back to `RUNNING`.
    #[inline]
    pub fn exit_idle(&mut self) {
        let sp = Arc::clone(&self.safepoint);
        sp.exit_idle(self);
    }

    /// Returns an RAII [`IdleGuard`] that keeps this mutator in `IDLE` until dropped.
    #[inline]
    pub fn idle_guard(&mut self) -> IdleGuard<'_, Ext> {
        self.enter_idle();
        IdleGuard { mutator: self }
    }

    /// Runs `f` while this mutator is in `IDLE` state (panic-safe).
    #[inline]
    pub fn in_idle<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let _guard = self.idle_guard();
        f()
    }

    // ========================================================================
    // Explicit Root Stack Helpers
    // ========================================================================

    /// Pushes a [`Value`] onto this mutator's GC-traced LIFO root stack.
    #[inline]
    pub fn push_root(&mut self, val: Value) -> usize {
        self.debug_assert_owner_thread();
        let idx = self.root_values.len();
        self.root_values.push(val);
        idx
    }

    /// Reads the current (possibly GC-relocated) [`Value`] at root slot `idx`.
    #[inline]
    pub fn get_root(&self, idx: usize) -> Value {
        self.debug_assert_owner_thread();
        self.root_values[idx]
    }

    /// Updates root slot `idx` with `val`.
    #[inline]
    pub fn set_root(&mut self, idx: usize, val: Value) {
        self.debug_assert_owner_thread();
        self.root_values[idx] = val;
    }

    /// Returns the current root-stack depth mark for later restoration via [`Self::pop_roots_to`].
    #[inline]
    pub fn root_mark(&self) -> usize {
        self.root_values.len()
    }

    /// Restores the root stack to a previously saved `mark`.
    #[inline]
    pub fn pop_roots_to(&mut self, mark: usize) {
        self.debug_assert_owner_thread();
        debug_assert!(mark <= self.root_values.len());
        self.root_values.truncate(mark);
    }

    /// Registers an external raw heap-pointer root (`*mut usize`).
    ///
    /// # Safety
    /// `slot` must remain valid and aligned until unregistered via [`Self::pop_external_root`].
    #[inline]
    pub unsafe fn push_external_word_root(&mut self, slot: *mut usize) {
        debug_assert_eq!((slot as usize) & ROOT_IS_VALUE, 0);
        self.external_roots.push(slot as usize);
    }

    /// Registers an external [`Value`] root (`*mut Value`, tagged with [`ROOT_IS_VALUE`]).
    ///
    /// # Safety
    /// `slot` must remain valid and aligned until unregistered via [`Self::pop_external_root`].
    #[inline]
    pub unsafe fn push_external_value_root(&mut self, slot: *mut Value) {
        debug_assert_eq!((slot as usize) & ROOT_IS_VALUE, 0);
        self.external_roots.push((slot as usize) | ROOT_IS_VALUE);
    }

    /// Pops the most recently pushed external root.
    #[inline]
    pub fn pop_external_root(&mut self) {
        self.external_roots.pop();
    }

    /// Returns the current external root depth for later truncation.
    #[inline]
    pub fn external_root_mark(&self) -> usize {
        self.external_roots.len()
    }

    /// Restores the external root stack to a previously saved `mark`.
    #[inline]
    pub fn pop_external_roots_to(&mut self, mark: usize) {
        debug_assert!(mark <= self.external_roots.len());
        self.external_roots.truncate(mark);
    }

    // ========================================================================
    // Stop-The-World Collection & Lock-Free TLAB Carving
    // ========================================================================

    /// Triggers a Stop-The-World full (`GcMode::Major`) collection across
    /// Nursery, Old-Gen Immix, and LOS, ensuring at least `needed` bytes remain
    /// free in the Nursery.
    pub fn collect(&mut self, needed: usize) -> CollectReport {
        self.collect_with_mode(needed, GcMode::Major)
    }

    /// Triggers a fast Stop-The-World Minor GC (`GcMode::Minor`), automatically
    /// escalating to Major GC only when Old-Gen/LOS growth crosses `major_gc_trigger`.
    pub fn collect_minor(&mut self, needed: usize) -> CollectReport {
        self.collect_with_mode(needed, GcMode::Minor)
    }

    /// Triggers a Stop-The-World Major GC (`GcMode::Major`) across all spaces.
    pub fn collect_major(&mut self, needed: usize) -> CollectReport {
        self.collect_with_mode(needed, GcMode::Major)
    }

    fn collect_with_mode(&mut self, needed: usize, mode: GcMode) -> CollectReport {
        let heap = Arc::clone(&self.heap);
        let sp = Arc::clone(&self.safepoint);
        let self_ptr = ptr::from_mut(self);
        let Some((mut outcome, stats, start_ticks, end_ticks, hook, finalizers_hook)) =
            sp.request_stop_the_world(&heap, self_ptr, needed, mode)
        else {
            return CollectReport::default();
        };

        // Run uniform post-STW `Mut::entomb()` on all unreachable droppable
        // objects (and emit any `BAML_GC_STATS=1` line) inside `in_native` so
        // slow native drops or stderr locking never block or deadlock peer STWs.
        // Revived cleanup instances are already safely rooted inside
        // `heap.finalizer_queue` (walked by `walk_all_roots` on every GC pass).
        if !outcome.pending_entombs.is_empty() || outcome.stats_line.is_some() {
            let heap_ref = Arc::clone(&self.heap);
            self.in_native(|| {
                outcome.run_post_stw_entombs(&heap_ref);
                outcome.print_stats_line();
            });
        }

        // Notify the scheduler's `run_finalizer_queue` task lock-free (zero BAML code ever
        // executes on the mutator stack during allocation or GC!). A turn of it is
        // also when `user_drops` run, if no other task has one sooner.
        if (outcome.revived_cleanup_count > 0 || !self.heap.user_drops.is_empty())
            && let Some((notify, ctx)) = finalizers_hook
        {
            notify(ctx as *const c_void);
        }

        if let Some(on_complete) = hook {
            on_complete(start_ticks, end_ticks, stats);
        }

        CollectReport {
            ran_collection: true,
            stats,
        }
    }

    /// Refills this mutator's private TLAB from `heap.bump` via lock-free CAS.
    #[inline]
    pub fn refill_tlab(&mut self, min_bytes: usize) -> bool {
        let desired = if self.heap.is_stress_gc() {
            min_bytes
        } else {
            self.tlab_size.max(min_bytes)
        };
        if let Some((start, limit)) = self.heap.try_carve_buffer(min_bytes, desired) {
            self.header.tlab_bump.set(start);
            self.header.tlab_limit.set(limit);
            true
        } else {
            false
        }
    }

    /// Allocates `size` bytes (rounded up to 16), zero-initialized, deriving BOTH
    /// `is_noscan_layout(layout)` and `droppable` registration directly from `layout`
    /// so callers cannot pass a mismatched `is_noscan` flag or forget droppable
    /// tracking (`NB-125`).
    pub fn alloc_raw_for_layout(&mut self, size: usize, layout: ObjectLayout) -> *mut u8 {
        self.debug_assert_owner_thread();
        let raw = self.alloc_raw_with_noscan(size, is_noscan_layout(layout));
        if is_droppable_layout(layout) {
            self.local_droppables
                .push(unsafe { thin_from_raw::<Object>(raw) });
        }
        raw
    }

    /// Allocates `size` bytes (rounded up to 16), zero-initialized, from this
    /// mutator's private Nursery TLAB (fast path), the non-moving Large Object
    /// Space (`> 8 KiB`), or triggers Minor GC on Nursery exhaustion.
    pub fn alloc_raw(&mut self, size: usize) -> *mut u8 {
        self.alloc_raw_with_noscan(size, false)
    }

    /// Like [`Self::alloc_raw`], tagging `> 8 KiB` LOS allocations with `is_noscan`
    /// so pointer-free leaves (`MapIndex`, `BigInt`) skip card scanning & grey queuing.
    pub fn alloc_raw_with_noscan(&mut self, size: usize, is_noscan: bool) -> *mut u8 {
        self.debug_assert_owner_thread();
        let aligned = checked_align_up_16(size.max(VALUE_ALIGN)).expect("allocation size overflow");

        if self.safepoint.is_stw_requested() {
            self.poll_safepoint();
        }

        // Large Object Space (> 8 KiB): never enters Nursery, never copied!
        if aligned > LARGE_OBJECT_THRESHOLD {
            if self.heap.is_stress_gc() {
                self.collect_minor(0);
            } else if self.heap.should_collect_major_for_large_object(aligned) {
                self.collect_major(0);
            }
            let ptr = match self.heap.try_alloc_large_object(aligned, is_noscan) {
                Some(ptr) => ptr,
                None => {
                    // Retry after at least one complete Major GC cycle to reclaim
                    // dead LOS extents (`NB-68`), looping if a peer concurrently
                    // won the STW race with a Minor GC or a non-collecting pause
                    // (such as a Native graft growing globals).
                    let before_major = self.heap.major_collections();
                    loop {
                        let report = self.collect_major(0);
                        if (report.ran_collection && report.stats.is_major)
                            || self.heap.major_collections() > before_major
                        {
                            break;
                        }
                    }
                    self.heap
                        .try_alloc_large_object(aligned, is_noscan)
                        .unwrap_or_else(|| {
                            self.heap.va.exhausted(
                                "large object space",
                                format_args!("requested {aligned} bytes after a major collection"),
                            )
                        })
                }
            };
            self.safepoint.sync_all_card_table_biases(&self.heap.cards);
            return ptr;
        }

        let mut did_pressure_gc = false;
        loop {
            if !did_pressure_gc
                && (self.heap.is_stress_gc()
                    || self.heap.should_collect_for_owned()
                    || self.heap.should_collect_for_external())
            {
                did_pressure_gc = true;
                self.collect_minor(aligned);
            }

            // 1. Fast path: bump inside this mutator's private Nursery TLAB.
            let cur = self.header.tlab_bump.get() as usize;
            let lim = self.header.tlab_limit.get() as usize;
            if cur != 0 && cur.saturating_add(aligned) <= lim {
                let result = self.header.tlab_bump.get();
                unsafe {
                    self.header.tlab_bump.set(result.add(aligned));
                    ptr::write_bytes(result, 0, aligned);
                }
                return result;
            }

            // 2. Refill private Nursery TLAB via lock-free CAS on `heap.bump`.
            if self.refill_tlab(aligned) {
                continue;
            }

            // 3. Nursery exhausted: trigger fast Minor GC (escalates to Major only on Old pressure).
            self.collect_minor(aligned);
        }
    }

    /// Watches a settled [`FutureObject`] until GC (see [`Heap::watch_future`]).
    /// Does not allocate or reach a safepoint.
    ///
    /// # Safety
    /// See [`Heap::watch_future`].
    pub unsafe fn watch_future(
        &self,
        future: ThinPtr<FutureObject>,
        on_unobserved: unsafe extern "C" fn(*mut c_void),
        on_observed: unsafe extern "C" fn(*mut c_void),
        data: *mut c_void,
    ) {
        // SAFETY: Caller upholds `Heap::watch_future`'s callback/data lifetime contract.
        unsafe {
            self.heap
                .watch_future(future, on_unobserved, on_observed, data);
        }
    }

    // ========================================================================
    // Typed Heap Object Allocators (100% aligned with `bex2_heap_types`)
    // ========================================================================

    /// Allocates an [`InstanceObject`] for `class` with `type_args` and `fields`
    /// (all rooted across allocation).
    ///
    /// Copies `type_tag` from `class`, initializes `identity_id = 0`, and
    /// registers the instance in `heap.cleanup_instances` when `class.cleanup.is_some()`.
    ///
    /// # Panics
    /// Panics if `type_args.len() != class.type_args` or `fields.len() != class.field_count`.
    ///
    /// # Safety
    /// `class` must point to a valid, initialized [`ClassObject`].
    pub unsafe fn alloc_instance(
        &mut self,
        class: ThinPtr<ClassObject>,
        type_args: &[Value],
        fields: &[Value],
    ) -> ThinPtr<InstanceObject> {
        let (expected_type_args, expected_fields, type_tag, has_cleanup) = unsafe {
            let cls_ref = class.as_ref();
            (
                *cls_ref.type_args(),
                *cls_ref.field_count(),
                *cls_ref.type_tag(),
                cls_ref.cleanup().is_some(),
            )
        };
        assert_eq!(
            type_args.len(),
            usize::from(expected_type_args),
            "InstanceObject type_args len mismatch"
        );
        assert_eq!(
            fields.len(),
            usize::from(expected_fields),
            "InstanceObject fields len mismatch"
        );

        let slot_count = type_args.len() + fields.len();
        let mark = self.root_mark();
        let ext_mark = self.external_root_mark();
        let mut class_word = class.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut class_word) };
        for &v in type_args {
            self.push_root(v);
        }
        for &v in fields {
            self.push_root(v);
        }

        let alloc_sz = instance_alloc_size(slot_count);
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::Instance);

        let class = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(class_word as *mut ())) };
        let prefix = prefix_mut!(raw, InstanceObject);
        let inst_ptr = unsafe {
            write_header(raw, ObjectLayout::Instance);
            (&raw mut (*prefix).type_args).write(expected_type_args);
            (&raw mut (*prefix).fields).write(expected_fields);
            (&raw mut (*prefix).type_tag).write(type_tag);
            (&raw mut (*prefix).class).write(class);
            (&raw mut (*prefix).identity_id).write(AtomicU32::new(0));
            let inst = thin_from_raw::<InstanceObject>(raw);
            let mut inst_mut = inst.as_mut();
            let dst = inst_mut.slots_mut();
            for (i, slot) in dst.iter_mut().enumerate() {
                *slot.get_mut() = self.get_root(mark + i);
            }
            inst
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }

        self.pop_roots_to(mark);
        self.pop_external_roots_to(ext_mark);

        if has_cleanup {
            self.heap.register_cleanup_instance(inst_ptr);
        }
        inst_ptr
    }

    /// Allocates an [`InstanceObject`] for `class` with all slots initialized to `Value::NULL`.
    ///
    /// # Safety
    /// `class` must point to a valid, initialized [`ClassObject`].
    pub unsafe fn alloc_instance_zeroed(
        &mut self,
        class: ThinPtr<ClassObject>,
    ) -> ThinPtr<InstanceObject> {
        let (type_args, field_count, type_tag, has_cleanup) = unsafe {
            let cls_ref = class.as_ref();
            (
                *cls_ref.type_args(),
                *cls_ref.field_count(),
                *cls_ref.type_tag(),
                cls_ref.cleanup().is_some(),
            )
        };
        let slot_count = usize::from(type_args) + usize::from(field_count);
        let alloc_sz = instance_alloc_size(slot_count);
        let mut class_word = class.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut class_word) };
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::Instance);
        self.pop_external_root();

        let class = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(class_word as *mut ())) };
        let prefix = prefix_mut!(raw, InstanceObject);
        let inst_ptr = unsafe {
            write_header(raw, ObjectLayout::Instance);
            (&raw mut (*prefix).type_args).write(type_args);
            (&raw mut (*prefix).fields).write(field_count);
            (&raw mut (*prefix).type_tag).write(type_tag);
            (&raw mut (*prefix).class).write(class);
            (&raw mut (*prefix).identity_id).write(AtomicU32::new(0));
            let inst = thin_from_raw::<InstanceObject>(raw);
            let mut inst_mut = inst.as_mut();
            for slot in inst_mut.slots_mut() {
                *slot.get_mut() = Value::NULL;
            }
            inst
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }

        if has_cleanup {
            self.heap.register_cleanup_instance(inst_ptr);
        }
        inst_ptr
    }

    /// Allocates a [`RustInstanceObject`] owning `payload` and `type_args`,
    /// registered in `droppable_objects` so `payload` is dropped post-STW via
    /// `entomb()` when unreachable.
    ///
    /// # Safety
    /// `class` must point to a valid, initialized [`ClassObject`].
    pub unsafe fn alloc_rust_instance(
        &mut self,
        class: ThinPtr<ClassObject>,
        payload: RustInstanceData,
        type_args: &[ThinPtr<TypeObject>],
    ) -> ThinPtr<RustInstanceObject> {
        let type_tag = unsafe { *class.as_ref().type_tag() };
        let mut class_word = class.addr().as_ptr() as usize;
        let mut arg_words: Vec<usize> = type_args
            .iter()
            .map(|t| t.addr().as_ptr() as usize)
            .collect();

        let ext_mark = self.external_root_mark();
        unsafe { self.push_external_word_root(&raw mut class_word) };
        for w in &mut arg_words {
            unsafe { self.push_external_word_root(&raw mut *w) };
        }

        let alloc_sz = rust_instance_alloc_size(arg_words.len());
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::RustInstance);
        self.pop_external_roots_to(ext_mark);

        let class = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(class_word as *mut ())) };
        let type_args_u16 = u16::try_from(arg_words.len()).expect("RustInstance type_args > u16");
        let prefix = prefix_mut!(raw, RustInstanceObject);
        let obj_ptr = unsafe {
            write_header(raw, ObjectLayout::RustInstance);
            (&raw mut (*prefix).type_args).write(type_args_u16);
            (&raw mut (*prefix).type_tag).write(type_tag);
            (&raw mut (*prefix).class).write(class);
            (&raw mut (*prefix).payload).write(payload);
            (&raw mut (*prefix).identity_id).write(std::sync::atomic::AtomicU64::new(0));
            let ri = thin_from_raw::<RustInstanceObject>(raw);
            let mut ri_mut = ri.as_mut();
            for (dst, &w) in ri_mut.slots_mut().iter_mut().zip(&arg_words) {
                *dst = ThinPtr::from_addr(NonNull::new_unchecked(w as *mut ()));
            }
            ri
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }

        self.heap.record_rust_instance();
        obj_ptr
    }

    /// Allocates an [`ArrayStorageObject`] with capacity `cap` (slots initialized
    /// to `Value::NULL`). Returns [`Sentinels::empty_array_storage`] when `cap == 0`.
    pub fn alloc_array_storage(&mut self, cap: usize) -> ThinPtr<ArrayStorageObject> {
        if cap == 0 {
            return self.heap.sentinels().empty_array_storage;
        }
        let raw =
            self.alloc_raw_for_layout(array_storage_alloc_size(cap), ObjectLayout::ArrayStorage);
        let prefix = prefix_mut!(raw, ArrayStorageObject);
        unsafe {
            write_header(raw, ObjectLayout::ArrayStorage);
            (&raw mut (*prefix).capacity).write(cap as u64);
            // `alloc_raw` zeroed the backing memory (`Value::NULL` is all zeroes),
            // and initializing explicitly via `SharedValue::new` makes it explicit.
            let storage = thin_from_raw::<ArrayStorageObject>(raw);
            let mut storage_mut = storage.as_mut();
            for slot in storage_mut.data_mut() {
                *slot.get_mut() = Value::NULL;
            }
            storage
        }
    }

    /// Allocates an empty [`ArrayObject`] backed by [`Sentinels::empty_array_storage`].
    pub fn alloc_array_empty(&mut self, ty: ThinPtr<TypeObject>) -> ThinPtr<ArrayObject> {
        let mut ty_word = ty.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut ty_word) };
        let raw = self.alloc_raw_for_layout(size_of::<ArrayObject>(), ObjectLayout::Array);
        self.pop_external_root();

        let ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(ty_word as *mut ())) };
        let empty_storage = self.heap.sentinels().empty_array_storage;
        unsafe {
            raw.cast::<ArrayObject>()
                .write(ArrayObject::new(ty, 0, empty_storage));
            thin_from_raw::<ArrayObject>(raw)
        }
    }

    /// Allocates an empty [`ArrayObject`] with pre-allocated storage of capacity `cap`
    /// (uses [`Sentinels::empty_array_storage`] when `cap == 0`).
    pub fn alloc_array_with_capacity(
        &mut self,
        ty: ThinPtr<TypeObject>,
        cap: usize,
    ) -> ThinPtr<ArrayObject> {
        if cap == 0 {
            return self.alloc_array_empty(ty);
        }
        let ext_mark = self.external_root_mark();
        let mut ty_word = ty.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut ty_word) };

        let storage = self.alloc_array_storage(cap);
        let mut storage_word = storage.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut storage_word) };

        let raw = self.alloc_raw_for_layout(size_of::<ArrayObject>(), ObjectLayout::Array);
        self.pop_external_roots_to(ext_mark);

        let ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(ty_word as *mut ())) };
        let storage =
            unsafe { ThinPtr::from_addr(NonNull::new_unchecked(storage_word as *mut ())) };
        unsafe {
            raw.cast::<ArrayObject>()
                .write(ArrayObject::new(ty, 0, storage));
            thin_from_raw::<ArrayObject>(raw)
        }
    }

    /// Allocates an [`ArrayObject`] initialized with `elements` (rooted across
    /// allocation). Uses [`Sentinels::empty_array_storage`] when `elements.is_empty()`.
    pub fn alloc_array(
        &mut self,
        ty: ThinPtr<TypeObject>,
        elements: &[Value],
    ) -> ThinPtr<ArrayObject> {
        if elements.is_empty() {
            return self.alloc_array_empty(ty);
        }

        let mark = self.root_mark();
        let ext_mark = self.external_root_mark();
        let mut ty_word = ty.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut ty_word) };
        for &e in elements {
            self.push_root(e);
        }

        let storage = self.alloc_array_storage(elements.len());
        let mut storage_word = storage.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut storage_word) };

        let raw = self.alloc_raw_for_layout(size_of::<ArrayObject>(), ObjectLayout::Array);

        let ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(ty_word as *mut ())) };
        let storage = unsafe {
            ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                storage_word as *mut (),
            ))
        };
        unsafe {
            let mut storage_mut = storage.as_mut();
            for (i, slot) in storage_mut.data_mut().iter_mut().enumerate() {
                *slot.get_mut() = self.get_root(mark + i);
            }
            let st_addr = storage.addr().as_ptr() as usize;
            if !self.heap.in_nursery(st_addr) {
                self.heap
                    .dirty_card_range(st_addr, array_storage_alloc_size(elements.len()));
            }
            raw.cast::<ArrayObject>()
                .write(ArrayObject::new(ty, elements.len() as u64, storage));
        }

        self.pop_roots_to(mark);
        self.pop_external_roots_to(ext_mark);
        unsafe { thin_from_raw::<ArrayObject>(raw) }
    }

    /// Allocates a [`MapEntriesObject`] with capacity `cap` (records zeroed to
    /// `Value::NULL`, trailing `[u32; cap]` hashes zeroed to `0`).
    /// Returns [`Sentinels::empty_map_entries`] when `cap == 0`.
    pub fn alloc_map_entries(&mut self, cap: usize) -> ThinPtr<MapEntriesObject> {
        if cap == 0 {
            return self.heap.sentinels().empty_map_entries;
        }
        let raw = self.alloc_raw_for_layout(map_entries_alloc_size(cap), ObjectLayout::MapEntries);
        let prefix = prefix_mut!(raw, MapEntriesObject);
        unsafe {
            write_header(raw, ObjectLayout::MapEntries);
            (&raw mut (*prefix).capacity).write(cap as u64);
            thin_from_raw::<MapEntriesObject>(raw)
        }
    }

    /// Allocates a [`MapIndexObject`] with `slot_count` slots (`0` or a power of
    /// two `>= 2`), zero-initialized.
    pub fn alloc_map_index(&mut self, slot_count: usize) -> ThinPtr<MapIndexObject> {
        let normalized = if slot_count == 0 {
            0
        } else {
            slot_count.max(2).next_power_of_two()
        };
        let raw =
            self.alloc_raw_for_layout(map_index_alloc_size(normalized), ObjectLayout::MapIndex);
        let prefix = prefix_mut!(raw, MapIndexObject);
        unsafe {
            write_header(raw, ObjectLayout::MapIndex);
            (&raw mut (*prefix).slot_count).write(normalized as u64);
            thin_from_raw::<MapIndexObject>(raw)
        }
    }

    /// Allocates an empty [`MapObject`] backed by [`Sentinels::empty_map_entries`].
    pub fn alloc_map(
        &mut self,
        key_ty: ThinPtr<TypeObject>,
        value_ty: ThinPtr<TypeObject>,
    ) -> ThinPtr<MapObject> {
        let ext_mark = self.external_root_mark();
        let mut key_ty_word = key_ty.addr().as_ptr() as usize;
        let mut val_ty_word = value_ty.addr().as_ptr() as usize;
        unsafe {
            self.push_external_word_root(&raw mut key_ty_word);
            self.push_external_word_root(&raw mut val_ty_word);
        }

        let raw = self.alloc_raw_for_layout(size_of::<MapObject>(), ObjectLayout::Map);
        self.pop_external_roots_to(ext_mark);

        let key_ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(key_ty_word as *mut ())) };
        let val_ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(val_ty_word as *mut ())) };
        let empty_entries = self.heap.sentinels().empty_map_entries;
        unsafe {
            raw.cast::<MapObject>()
                .write(MapObject::new(key_ty, val_ty, empty_entries));
            thin_from_raw::<MapObject>(raw)
        }
    }

    /// Allocates an empty [`MapObject`] with pre-allocated entry capacity
    /// (`initial_cap == 0` uses [`Sentinels::empty_map_entries`]).
    pub fn alloc_map_with_capacity(
        &mut self,
        key_ty: ThinPtr<TypeObject>,
        value_ty: ThinPtr<TypeObject>,
        initial_cap: usize,
    ) -> ThinPtr<MapObject> {
        if initial_cap == 0 {
            return self.alloc_map(key_ty, value_ty);
        }

        let ext_mark = self.external_root_mark();
        let mut key_ty_word = key_ty.addr().as_ptr() as usize;
        let mut val_ty_word = value_ty.addr().as_ptr() as usize;
        unsafe {
            self.push_external_word_root(&raw mut key_ty_word);
            self.push_external_word_root(&raw mut val_ty_word);
        }

        let cap = initial_cap.next_power_of_two().max(4);
        let entries = self.alloc_map_entries(cap);
        let mut entries_word = entries.addr().as_ptr() as usize;
        unsafe { self.push_external_word_root(&raw mut entries_word) };

        let (mut index_word, mask) = if cap > 8 {
            let slot_count = (cap * 2).next_power_of_two();
            let idx = self.alloc_map_index(slot_count);
            #[allow(clippy::cast_possible_truncation)]
            let mask = (slot_count - 1) as u32;
            (idx.addr().as_ptr() as usize, mask)
        } else {
            (0usize, 0u32)
        };
        if index_word != 0 {
            unsafe { self.push_external_word_root(&raw mut index_word) };
        }

        let raw = self.alloc_raw_for_layout(size_of::<MapObject>(), ObjectLayout::Map);
        self.pop_external_roots_to(ext_mark);

        let key_ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(key_ty_word as *mut ())) };
        let val_ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(val_ty_word as *mut ())) };
        let entries =
            unsafe { ThinPtr::from_addr(NonNull::new_unchecked(entries_word as *mut ())) };
        let index = NonNull::new(index_word as *mut ()).map(|nn| unsafe { ThinPtr::from_addr(nn) });

        unsafe {
            let mut map = MapObject::new(key_ty, val_ty, entries);
            map.index = index;
            map.mask = mask;
            raw.cast::<MapObject>().write(map);
            thin_from_raw::<MapObject>(raw)
        }
    }

    /// Allocates an immutable UTF-8 string copying `s`.
    ///
    /// - Strings of `<= SmallStringObject::MAX_LEN` (29) bytes are stored inline
    ///   in a [`SmallStringObject`] with **no** `droppable_objects` registration.
    /// - Longer strings are stored in a [`StringObject`] backed by an off-heap
    ///   [`SharedStr`] and registered in `droppable_objects`.
    pub fn alloc_string(&mut self, s: &str) -> ThinPtr<Object> {
        if let Some(small) = SmallStringObject::new(s) {
            let raw = self
                .alloc_raw_for_layout(size_of::<SmallStringObject>(), ObjectLayout::SmallString);
            unsafe {
                raw.cast::<SmallStringObject>().write(small);
                return thin_from_raw::<Object>(raw);
            }
        }
        let _ = self.check_external_bytes_cap(s.len(), "string", None);
        let shared = SharedStr::from(s);
        let ptr = self.alloc_string_from_shared_checked(shared, true);
        unsafe { ptr.cast::<Object>() }
    }

    /// Enforces the heap's external-byte cap (no-op on native where
    /// `external_bytes_hard_limit()` is `None`), collecting and retrying once
    /// if reclamation might free enough headroom.
    ///
    /// When `shared_backing` is `Some(ptr)` (meaning another live reference
    /// shares the same backing), a backing already tracked by this heap is not
    /// charged a second time and this method returns `false`.
    fn check_external_bytes_cap(
        &mut self,
        byte_len: usize,
        kind: &str,
        shared_backing: Option<usize>,
    ) -> bool {
        let Some(max_bytes) = self.heap.external_bytes_hard_limit() else {
            return true;
        };
        if let Some(ptr) = shared_backing
            && self.heap.is_external_backing_tracked(ptr)
        {
            return false;
        }
        if byte_len > max_bytes {
            self.heap.va.exhausted(
                "heap",
                format_args!("{kind} allocation of {byte_len} bytes exceeds limit"),
            );
        }
        let cur_ext = self.heap.estimated_external_bytes_live();
        if cur_ext.saturating_add(byte_len) > max_bytes {
            self.collect_major(0);
            if let Some(ptr) = shared_backing
                && self.heap.is_external_backing_tracked(ptr)
            {
                return false;
            }
            let after = self.heap.estimated_external_bytes_live();
            if after.saturating_add(byte_len) > max_bytes {
                self.heap.va.exhausted(
                    "heap",
                    format_args!("{kind} allocation of {byte_len} bytes exceeds limit"),
                );
            }
        }
        true
    }

    /// Allocates a [`StringObject`] wrapping an existing [`SharedStr`] and
    /// registers it in `droppable_objects` + external-bytes pressure tracking.
    pub fn alloc_string_from_shared(&mut self, s: SharedStr) -> ThinPtr<StringObject> {
        let should_charge = self.check_external_bytes_cap(
            s.byte_len(),
            "string",
            (!s.is_unique()).then_some(s.as_ptr() as usize),
        );
        self.alloc_string_from_shared_checked(s, should_charge)
    }

    fn alloc_string_from_shared_checked(
        &mut self,
        s: SharedStr,
        should_charge: bool,
    ) -> ThinPtr<StringObject> {
        let byte_len = s.byte_len();
        let char_len = s.char_len();
        let backing_ptr = s.as_ptr() as usize;
        let raw = self.alloc_raw_for_layout(size_of::<StringObject>(), ObjectLayout::String);
        let obj = unsafe {
            raw.cast::<StringObject>().write(StringObject::new(
                StringHash::zero(),
                byte_len as u64,
                char_len as u64,
                Some(s),
            ));
            thin_from_raw::<StringObject>(raw)
        };
        let was_tracked = self.heap.track_external_backing(backing_ptr);
        if should_charge || !was_tracked {
            self.heap.record_external_bytes(byte_len);
        }
        obj
    }

    /// Allocates a [`StringSliceObject`] owning a fresh [`SharedStr`] copy of `s`
    /// and registers it in `droppable_objects`.
    pub fn alloc_string_slice(&mut self, s: &str) -> ThinPtr<StringSliceObject> {
        let _ = self.check_external_bytes_cap(s.len(), "string", None);
        let shared = SharedStr::from(s);
        let byte_len = u32::try_from(shared.byte_len()).expect("StringSlice byte_len > u32");
        let char_len = u32::try_from(shared.char_len()).expect("StringSlice char_len > u32");
        let obj = self.alloc_string_slice_parts(shared, 0, byte_len, char_len);
        self.heap.record_external_bytes(byte_len as usize);
        obj
    }

    /// Allocates a [`StringSliceObject`] referencing `[offset .. offset + byte_len]`
    /// inside an existing [`SharedStr`], registered in `droppable_objects`.
    pub fn alloc_string_slice_parts(
        &mut self,
        text: SharedStr,
        offset: u32,
        byte_len: u32,
        char_len: u32,
    ) -> ThinPtr<StringSliceObject> {
        let backing_ptr = text.as_ptr() as usize;
        let raw =
            self.alloc_raw_for_layout(size_of::<StringSliceObject>(), ObjectLayout::StringSlice);
        let obj = unsafe {
            raw.cast::<StringSliceObject>()
                .write(StringSliceObject::new(
                    StringHash::zero(),
                    byte_len,
                    char_len,
                    Some(text),
                    offset,
                ));
            thin_from_raw::<StringSliceObject>(raw)
        };
        let _ = self.heap.track_external_backing(backing_ptr);
        obj
    }

    /// Allocates a fixed-length [`BytesObject`] copying `bytes` into an off-heap
    /// [`ThinArc<[u8]>`] and registering non-empty buffers in `droppable_objects`.
    pub fn alloc_bytes(&mut self, bytes: &[u8]) -> ThinPtr<BytesObject> {
        if bytes.is_empty() {
            let raw = self.alloc_raw_for_layout(size_of::<BytesObject>(), ObjectLayout::Bytes);
            return unsafe {
                raw.cast::<BytesObject>().write(BytesObject::empty());
                thin_from_raw::<BytesObject>(raw)
            };
        }
        let _ = self.check_external_bytes_cap(bytes.len(), "bytes", None);
        self.alloc_bytes_from_arc_checked(ThinArc::<[u8]>::from(bytes), true)
    }

    /// Allocates a [`BytesObject`] wrapping an existing [`ThinArc<[u8]>`] with
    /// zero copying, registering non-empty buffers in `droppable_objects`.
    pub fn alloc_bytes_from_arc(&mut self, arc: ThinArc<[u8]>) -> ThinPtr<BytesObject> {
        let len = arc.len();
        if len == 0 {
            let raw = self.alloc_raw_for_layout(size_of::<BytesObject>(), ObjectLayout::Bytes);
            return unsafe {
                raw.cast::<BytesObject>().write(BytesObject::empty());
                thin_from_raw::<BytesObject>(raw)
            };
        }
        let should_charge = self.check_external_bytes_cap(
            len,
            "bytes",
            (!arc.is_unique()).then_some(arc.as_ptr() as usize),
        );
        self.alloc_bytes_from_arc_checked(arc, should_charge)
    }

    fn alloc_bytes_from_arc_checked(
        &mut self,
        arc: ThinArc<[u8]>,
        should_charge: bool,
    ) -> ThinPtr<BytesObject> {
        let len = arc.len();
        let backing_ptr = arc.as_ptr() as usize;
        let raw = self.alloc_raw_for_layout(size_of::<BytesObject>(), ObjectLayout::Bytes);
        let obj = unsafe {
            raw.cast::<BytesObject>().write(BytesObject::from_arc(arc));
            thin_from_raw::<BytesObject>(raw)
        };
        let was_tracked = self.heap.track_external_backing(backing_ptr);
        if should_charge || !was_tracked {
            self.heap.record_external_bytes(len);
        }
        obj
    }

    /// Allocates a [`BigIntObject`] from little-endian two's-complement `limbs`
    /// (canonicalized to minimal two's-complement form, always `>= 1` limb).
    pub fn alloc_bigint(&mut self, limbs: &[u64]) -> ThinPtr<BigIntObject> {
        let mut len = limbs.len();
        while len > 1 {
            let top = limbs[len - 1];
            let prev_sign = limbs[len - 2] >> 63;
            if (top == 0 && prev_sign == 0) || (top == u64::MAX && prev_sign == 1) {
                len -= 1;
            } else {
                break;
            }
        }
        let actual_len = len.max(1);
        let raw = self.alloc_raw_for_layout(bigint_alloc_size(actual_len), ObjectLayout::BigInt);
        let prefix = prefix_mut!(raw, BigIntObject);
        unsafe {
            write_header(raw, ObjectLayout::BigInt);
            (&raw mut (*prefix).limb_count).write(actual_len as u64);
            let bi = thin_from_raw::<BigIntObject>(raw);
            let mut bi_mut = bi.as_mut();
            let dst = bi_mut.limbs_mut();
            if limbs.is_empty() {
                dst[0] = 0;
            } else {
                dst.copy_from_slice(&limbs[..actual_len]);
            }
            bi
        }
    }

    /// Allocates a [`BigIntObject`] representing a signed `i128`.
    pub fn alloc_bigint_i128(&mut self, v: i128) -> ThinPtr<BigIntObject> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let lo = v as u64;
        #[allow(clippy::cast_sign_loss)]
        let hi = (v >> 64) as u64;
        self.alloc_bigint(&[lo, hi])
    }

    /// Allocates a typed [`TupleObject`] containing `(ty, value)` pairs
    /// (all `ty` pointers and `value`s rooted across allocation).
    pub fn alloc_tuple(&mut self, elems: &[(ThinPtr<TypeObject>, Value)]) -> ThinPtr<TupleObject> {
        let mark = self.root_mark();
        let ext_mark = self.external_root_mark();
        let mut ty_words: Vec<usize> = elems
            .iter()
            .map(|(ty, _)| ty.addr().as_ptr() as usize)
            .collect();
        for w in &mut ty_words {
            unsafe { self.push_external_word_root(&raw mut *w) };
        }
        for &(_, v) in elems {
            self.push_root(v);
        }

        let alloc_sz = tuple_alloc_size(elems.len());
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::Tuple);
        let len_u32 = u32::try_from(elems.len()).expect("TupleObject len > u32");
        let prefix = prefix_mut!(raw, TupleObject);
        let tup = unsafe {
            write_header(raw, ObjectLayout::Tuple);
            (&raw mut (*prefix).len).write(len_u32);
            let t = thin_from_raw::<TupleObject>(raw);
            let mut t_mut = t.as_mut();
            for (i, (slot, &ty_w)) in t_mut.data_mut().iter_mut().zip(&ty_words).enumerate() {
                *slot = TupleSlot {
                    ty: ThinPtr::from_addr(NonNull::new_unchecked(ty_w as *mut ())),
                    value: self.get_root(mark + i),
                };
            }
            t
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }
        self.pop_roots_to(mark);
        self.pop_external_roots_to(ext_mark);
        tup
    }

    /// Allocates a [`CellObject`] initialized with `val` (rooted across allocation).
    pub fn alloc_cell(&mut self, val: Value) -> ThinPtr<CellObject> {
        let mark = self.root_mark();
        let idx = self.push_root(val);
        let raw = self.alloc_raw_for_layout(size_of::<CellObject>(), ObjectLayout::Cell);
        let relocated = self.get_root(idx);
        self.pop_roots_to(mark);

        unsafe {
            raw.cast::<CellObject>().write(CellObject::new(relocated));
            thin_from_raw::<CellObject>(raw)
        }
    }

    /// Allocates a [`ClosureObject`] using `function`'s `layout` and `entry`,
    /// packing `type_args` followed by `cells` into Kai's 8-byte `[ClosureCapture]` tail.
    ///
    /// # Panics
    /// Panics if `type_args.len() != function.type_args.len()` or
    /// `cells.len() != function.capture_count`.
    ///
    /// # Safety
    /// `function` must point to a valid, initialized, arena-resident [`RawFunctionObject`].
    pub unsafe fn alloc_closure(
        &mut self,
        function: ThinPtr<RawFunctionObject>,
        type_args: &[ThinPtr<TypeObject>],
        cells: &[ThinPtr<CellObject>],
    ) -> ThinPtr<ClosureObject> {
        let (layout, entry) = unsafe {
            let f = function.as_ref();
            (f.layout, f.entry)
        };
        unsafe { self.alloc_closure_with_entry(layout, entry, function, type_args, cells) }
    }

    /// Like [`Self::alloc_closure`] with explicit `layout` and `entry` stub.
    ///
    /// # Safety
    /// `function` must point to a valid, initialized, arena-resident [`RawFunctionObject`].
    pub unsafe fn alloc_closure_with_entry(
        &mut self,
        layout: CalleeLayout,
        entry: EntryPoint,
        function: ThinPtr<RawFunctionObject>,
        type_args: &[ThinPtr<TypeObject>],
        cells: &[ThinPtr<CellObject>],
    ) -> ThinPtr<ClosureObject> {
        let (expected_type_args, expected_captures) = unsafe {
            let f = function.as_ref();
            #[allow(clippy::cast_possible_truncation)]
            (f.type_args.len() as usize, f.capture_count as usize)
        };
        assert_eq!(
            type_args.len(),
            expected_type_args,
            "ClosureObject type_args len mismatch"
        );
        assert_eq!(
            cells.len(),
            expected_captures,
            "ClosureObject capture_count mismatch"
        );

        let ext_mark = self.external_root_mark();
        let mut fn_word = function.addr().as_ptr() as usize;
        let mut ty_words: Vec<usize> = type_args
            .iter()
            .map(|t| t.addr().as_ptr() as usize)
            .collect();
        let mut cell_words: Vec<usize> = cells.iter().map(|c| c.addr().as_ptr() as usize).collect();

        unsafe { self.push_external_word_root(&raw mut fn_word) };
        for w in &mut ty_words {
            unsafe { self.push_external_word_root(&raw mut *w) };
        }
        for w in &mut cell_words {
            unsafe { self.push_external_word_root(&raw mut *w) };
        }

        let total_captures = ty_words.len() + cell_words.len();
        let alloc_sz = closure_alloc_size(total_captures);
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::Closure);
        self.pop_external_roots_to(ext_mark);

        let function = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(fn_word as *mut ())) };
        let prefix = prefix_mut!(raw, ClosureObject);
        let clo = unsafe {
            write_header(raw, ObjectLayout::Closure);
            (&raw mut (*prefix).layout).write(layout);
            (&raw mut (*prefix).entry).write(entry);
            (&raw mut (*prefix).function).write(function);
            (&raw mut (*prefix).identity_id).write(std::sync::atomic::AtomicU64::new(0));
            let clo = thin_from_raw::<ClosureObject>(raw);
            let mut clo_mut = clo.as_mut();
            let dst = clo_mut.captures_mut();
            for (i, &w) in ty_words.iter().enumerate() {
                dst[i] = ClosureCapture {
                    generic: ThinPtr::from_addr(NonNull::new_unchecked(w as *mut ())),
                };
            }
            for (i, &w) in cell_words.iter().enumerate() {
                dst[ty_words.len() + i] = ClosureCapture {
                    cell: ThinPtr::from_addr(NonNull::new_unchecked(w as *mut ())),
                };
            }
            clo
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }
        clo
    }

    /// Allocates a [`BoundMethodObject`] binding `receiver` and `type_args`
    /// using `function`'s `layout` and `entry`.
    ///
    /// # Safety
    /// `function` must point to a valid, initialized, arena-resident [`RawFunctionObject`].
    pub unsafe fn alloc_bound_method(
        &mut self,
        function: ThinPtr<RawFunctionObject>,
        receiver: Value,
        type_args: &[ThinPtr<TypeObject>],
    ) -> ThinPtr<BoundMethodObject> {
        let (layout, entry) = unsafe {
            let f = function.as_ref();
            (f.layout, f.entry)
        };
        unsafe { self.alloc_bound_method_with_entry(layout, entry, function, receiver, type_args) }
    }

    /// Like [`Self::alloc_bound_method`] with explicit `layout` and `entry` stub.
    ///
    /// # Safety
    /// `function` must point to a valid, initialized, arena-resident [`RawFunctionObject`].
    pub unsafe fn alloc_bound_method_with_entry(
        &mut self,
        layout: CalleeLayout,
        entry: EntryPoint,
        function: ThinPtr<RawFunctionObject>,
        receiver: Value,
        type_args: &[ThinPtr<TypeObject>],
    ) -> ThinPtr<BoundMethodObject> {
        #[allow(clippy::cast_possible_truncation)]
        let expected_type_args = unsafe { function.as_ref().type_args.len() as usize };
        assert_eq!(
            type_args.len(),
            expected_type_args,
            "BoundMethodObject type_args len mismatch"
        );

        let mark = self.root_mark();
        let ext_mark = self.external_root_mark();
        let mut fn_word = function.addr().as_ptr() as usize;
        let mut arg_words: Vec<usize> = type_args
            .iter()
            .map(|t| t.addr().as_ptr() as usize)
            .collect();
        unsafe { self.push_external_word_root(&raw mut fn_word) };
        for w in &mut arg_words {
            unsafe { self.push_external_word_root(&raw mut *w) };
        }
        let r_recv = self.push_root(receiver);

        let alloc_sz = bound_method_alloc_size(arg_words.len());
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::BoundMethod);
        let relocated_recv = self.get_root(r_recv);
        self.pop_roots_to(mark);
        self.pop_external_roots_to(ext_mark);

        let function = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(fn_word as *mut ())) };
        let prefix = prefix_mut!(raw, BoundMethodObject);
        let bm = unsafe {
            write_header(raw, ObjectLayout::BoundMethod);
            (&raw mut (*prefix).layout).write(layout);
            (&raw mut (*prefix).entry).write(entry);
            (&raw mut (*prefix).function).write(function);
            (&raw mut (*prefix).receiver).write(relocated_recv);
            let bm = thin_from_raw::<BoundMethodObject>(raw);
            let mut bm_mut = bm.as_mut();
            for (dst, &w) in bm_mut.type_args_mut().iter_mut().zip(&arg_words) {
                *dst = ThinPtr::from_addr(NonNull::new_unchecked(w as *mut ()));
            }
            bm
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }
        bm
    }

    /// Allocates a [`RealizedFunctionObject`] applying `type_args` to `function`.
    ///
    /// # Safety
    /// `function` must point to a valid, initialized, arena-resident [`RawFunctionObject`].
    pub unsafe fn alloc_realized_function(
        &mut self,
        function: ThinPtr<RawFunctionObject>,
        type_args: &[ThinPtr<TypeObject>],
    ) -> ThinPtr<RealizedFunctionObject> {
        let (layout, entry) = unsafe {
            let f = function.as_ref();
            (f.layout, f.entry)
        };
        unsafe { self.alloc_realized_function_with_entry(layout, entry, function, type_args) }
    }

    /// Like [`Self::alloc_realized_function`] with explicit `layout` and `entry` stub.
    ///
    /// # Safety
    /// `function` must point to a valid, initialized, arena-resident [`RawFunctionObject`].
    pub unsafe fn alloc_realized_function_with_entry(
        &mut self,
        layout: CalleeLayout,
        entry: EntryPoint,
        function: ThinPtr<RawFunctionObject>,
        type_args: &[ThinPtr<TypeObject>],
    ) -> ThinPtr<RealizedFunctionObject> {
        #[allow(clippy::cast_possible_truncation)]
        let expected_type_args = unsafe { function.as_ref().type_args.len() as usize };
        assert_eq!(
            type_args.len(),
            expected_type_args,
            "RealizedFunctionObject type_args len mismatch"
        );

        let ext_mark = self.external_root_mark();
        let mut fn_word = function.addr().as_ptr() as usize;
        let mut arg_words: Vec<usize> = type_args
            .iter()
            .map(|t| t.addr().as_ptr() as usize)
            .collect();
        unsafe { self.push_external_word_root(&raw mut fn_word) };
        for w in &mut arg_words {
            unsafe { self.push_external_word_root(&raw mut *w) };
        }

        let alloc_sz = realized_function_alloc_size(arg_words.len());
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::RealizedFunction);
        self.pop_external_roots_to(ext_mark);

        let function = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(fn_word as *mut ())) };
        let prefix = prefix_mut!(raw, RealizedFunctionObject);
        let rf = unsafe {
            write_header(raw, ObjectLayout::RealizedFunction);
            (&raw mut (*prefix).layout).write(layout);
            (&raw mut (*prefix).entry).write(entry);
            (&raw mut (*prefix).function).write(function);
            let rf = thin_from_raw::<RealizedFunctionObject>(raw);
            let mut rf_mut = rf.as_mut();
            for (dst, &w) in rf_mut.type_args_mut().iter_mut().zip(&arg_words) {
                *dst = ThinPtr::from_addr(NonNull::new_unchecked(w as *mut ()));
            }
            rf
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }
        rf
    }

    /// Allocates a 64-byte [`FutureObject`] associated with `task`.
    pub fn alloc_future(&mut self, task: u64) -> ThinPtr<FutureObject> {
        self.alloc_future_typed(task, None)
    }

    /// Allocates a 64-byte [`FutureObject`] associated with `task` and realized
    /// `Future<T, E>` runtime type `ty` (rooted across allocation).
    pub fn alloc_future_typed(
        &mut self,
        task: u64,
        ty: Option<ThinPtr<TypeObject>>,
    ) -> ThinPtr<FutureObject> {
        let ext_mark = self.external_root_mark();
        let mut ty_word = ty.map_or(0usize, |p| p.addr().as_ptr() as usize);
        if ty_word != 0 {
            unsafe { self.push_external_word_root(&raw mut ty_word) };
        }
        let raw = self.alloc_raw_for_layout(size_of::<FutureObject>(), ObjectLayout::Future);
        let live_ty = NonNull::new(ty_word as *mut ()).map(|nn| unsafe { ThinPtr::from_addr(nn) });
        let fut = unsafe {
            raw.cast::<FutureObject>()
                .write(FutureObject::with_ty(task, live_ty));
            thin_from_raw::<FutureObject>(raw)
        };
        if live_ty.is_some() && !self.heap.in_nursery(raw as usize) {
            self.heap
                .dirty_card_range(raw as usize, size_of::<FutureObject>());
        }
        self.pop_external_roots_to(ext_mark);
        fut
    }

    /// Allocates a `TypeObject` holding `RealizedTy::Future(ok_ty, err_ty)` from
    /// two live `TypeObject` pointers (cloning their `RealizedTy` values before
    /// allocation so GC cannot invalidate them).
    pub fn alloc_future_ty_from_parts(
        &mut self,
        ok_ty: ThinPtr<TypeObject>,
        err_ty: ThinPtr<TypeObject>,
    ) -> ThinPtr<TypeObject> {
        let ok = unsafe { ok_ty.as_ref().ty.clone() };
        let err = unsafe { err_ty.as_ref().ty.clone() };
        self.alloc_type(None, RealizedTy::Future(Box::new(ok), Box::new(err)))
    }

    /// Allocates a [`HostClosureObject`] owning `handle` and referencing
    /// `return_ty`, `throws_ty`, and `params`, registered in `droppable_objects`
    /// so `handle` is dropped post-STW via `DeferredDrop` when unreachable.
    pub fn alloc_host_closure(
        &mut self,
        layout: CalleeLayout,
        entry: EntryPoint,
        handle: ThinArc<()>,
        return_ty: ThinPtr<TypeObject>,
        throws_ty: ThinPtr<TypeObject>,
        params: &[ThinPtr<TypeObject>],
    ) -> ThinPtr<HostClosureObject> {
        let ext_mark = self.external_root_mark();
        let mut ret_word = return_ty.addr().as_ptr() as usize;
        let mut throws_word = throws_ty.addr().as_ptr() as usize;
        let mut param_words: Vec<usize> =
            params.iter().map(|p| p.addr().as_ptr() as usize).collect();
        unsafe {
            self.push_external_word_root(&raw mut ret_word);
            self.push_external_word_root(&raw mut throws_word);
        }
        for w in &mut param_words {
            unsafe { self.push_external_word_root(&raw mut *w) };
        }

        let alloc_sz = host_closure_alloc_size(param_words.len());
        let raw = self.alloc_raw_for_layout(alloc_sz, ObjectLayout::HostClosure);
        self.pop_external_roots_to(ext_mark);

        let return_ty = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(ret_word as *mut ())) };
        let throws_ty =
            unsafe { ThinPtr::from_addr(NonNull::new_unchecked(throws_word as *mut ())) };
        let prefix = prefix_mut!(raw, HostClosureObject);
        let hc = unsafe {
            write_header(raw, ObjectLayout::HostClosure);
            (&raw mut (*prefix).layout).write(layout);
            (&raw mut (*prefix).entry).write(entry);
            (&raw mut (*prefix).handle).write(handle);
            (&raw mut (*prefix).return_ty).write(return_ty);
            (&raw mut (*prefix).throws_ty).write(throws_ty);
            (&raw mut (*prefix).arity).write(param_words.len() as u64);
            let obj = thin_from_raw::<HostClosureObject>(raw);
            let mut obj_mut = obj.as_mut();
            for (dst, &w) in obj_mut.params_mut().iter_mut().zip(&param_words) {
                *dst = ThinPtr::from_addr(NonNull::new_unchecked(w as *mut ()));
            }
            obj
        };
        if !self.heap.in_nursery(raw as usize) {
            self.heap.dirty_card_range(raw as usize, alloc_sz);
        }
        hc
    }

    /// Interns an immutable [`TypeObject`] in the heap's immortal type arena (`NB-14`).
    ///
    /// Interned [`TypeObject`]s never enter the Nursery, never move across GC,
    /// never register in `local_droppables`, and are deduplicated by `(canonical_id, ty)`.
    pub fn alloc_type(
        &mut self,
        canonical_id: Option<NonZeroU64>,
        ty: RealizedTy<TypeHead>,
    ) -> ThinPtr<TypeObject> {
        self.heap.intern_type_with_id(canonical_id, ty)
    }
}

impl<Ext: MutatorExt> Drop for Mutator<Ext> {
    fn drop(&mut self) {
        let identity = ptr::from_mut(self).cast::<u8>();
        self.safepoint.unregister_mutator(
            identity,
            &self.safepoint_state,
            &self.heap,
            &mut self.local_droppables,
        );
    }
}

#[cfg(test)]
mod external_bytes_cap_tests {
    use super::*;

    fn obj_value<T>(ptr: ThinPtr<T>) -> Value {
        unsafe {
            Value::object(
                bex2_heap_types::TruncatedTypeTag::from_raw(100),
                ptr.cast::<Object>(),
            )
        }
    }

    #[test]
    fn surviving_young_external_bytes_enforces_cap_after_minor_gc() {
        let mut mutator = Mutator::standalone(64 * 1024);
        mutator.heap().set_test_external_bytes_hard_limit(16 * 1024);

        let b1 = mutator.alloc_bytes(&vec![0xAA; 10 * 1024]);
        let _r1 = mutator.push_root(obj_value(b1));

        // Minor GC keeps `b1` in Nursery and carries its 10 KiB into `young_external_bytes_live`.
        mutator.collect_minor(0);
        assert_eq!(
            mutator
                .heap()
                .young_external_bytes_live
                .load(Ordering::Relaxed),
            10 * 1024
        );

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _b2 = mutator.alloc_bytes(&vec![0xBB; 10 * 1024]);
        }));
        assert!(
            res.is_err(),
            "second 10 KiB allocation must trip 16 KiB external-byte cap after Minor GC"
        );
    }

    #[test]
    fn live_shared_backings_are_not_double_charged() {
        let mut mutator = Mutator::standalone(64 * 1024);
        mutator.heap().set_test_external_bytes_hard_limit(16 * 1024);

        // Wrapping clones of a live tracked ThinArc<[u8]> must not double-charge.
        let arc = ThinArc::<[u8]>::from(vec![0x11u8; 10 * 1024].as_slice());
        let b1 = mutator.alloc_bytes_from_arc(arc.clone());
        let _r1 = mutator.push_root(obj_value(b1));
        for _ in 0..4 {
            let b_clone = mutator.alloc_bytes_from_arc(arc.clone());
            let _ = mutator.push_root(obj_value(b_clone));
        }

        // Same for SharedStr + StringSliceObject: even if the original StringObject dies
        // in Minor GC, a surviving StringSliceObject keeps the backing refcount > 0.
        mutator.pop_roots_to(0);
        mutator.collect_major(0);

        let text = SharedStr::from("a".repeat(10 * 1024).as_str());
        let ptr = text.as_ptr() as usize;
        let _dead_str = mutator.alloc_string_from_shared(text.clone());
        let slice = mutator.alloc_string_slice_parts(text.clone(), 0, 1024, 1024);
        let _r_slice = mutator.push_root(obj_value(slice));

        mutator.collect_minor(0);
        assert!(
            mutator.heap().is_external_backing_tracked(ptr),
            "surviving StringSliceObject must keep shared backing tracked across Minor GC"
        );
        // Re-wrapping another clone of the still-live backing must not double-charge.
        let s2 = mutator.alloc_string_from_shared(text.clone());
        let _r_s2 = mutator.push_root(obj_value(s2));
        drop(text);
    }

    #[test]
    fn minor_gc_untracks_dead_backings_preventing_aba_reuse_bytes() {
        let mut mutator = Mutator::standalone(64 * 1024);
        mutator.heap().set_test_external_bytes_hard_limit(16 * 1024);

        // 1. Allocate an unrooted 10 KiB BytesObject and record its backing address.
        let arc_a = ThinArc::<[u8]>::from(vec![0xAAu8; 10 * 1024].as_slice());
        let addr_a = arc_a.as_ptr() as usize;
        let _dead = mutator.alloc_bytes_from_arc(arc_a);
        assert!(mutator.heap().is_external_backing_tracked(addr_a));

        // 2. Run Minor GC ONLY (no Major GC). The dead wrapper is extracted and its
        //    backing is untracked during STW strictly before post-STW Drop frees it.
        mutator.collect_minor(0);
        assert!(
            !mutator.heap().is_external_backing_tracked(addr_a),
            "dead backing must be removed from tracked map during Minor GC before reuse"
        );

        // 3. Allocate a new cloned backing (likely reusing `addr_a` from the allocator
        //    with `!is_unique()`), root it, and verify a second distinct cloned 10 KiB
        //    backing IS charged and trips the 16 KiB cap.
        let arc_b = ThinArc::<[u8]>::from(vec![0xBBu8; 10 * 1024].as_slice());
        let _hold_b = arc_b.clone();
        assert!(!arc_b.is_unique());
        let b1 = mutator.alloc_bytes_from_arc(arc_b);
        let _r1 = mutator.push_root(obj_value(b1));

        let arc_c = ThinArc::<[u8]>::from(vec![0xCCu8; 10 * 1024].as_slice());
        let _hold_c = arc_c.clone();
        assert!(!arc_c.is_unique());
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _b2 = mutator.alloc_bytes_from_arc(arc_c);
        }));
        assert!(
            res.is_err(),
            "second distinct cloned 10 KiB backing must be charged and trip the 16 KiB cap"
        );
    }

    #[test]
    fn minor_gc_untracks_dead_backings_preventing_aba_reuse_string() {
        let mut mutator = Mutator::standalone(64 * 1024);
        mutator.heap().set_test_external_bytes_hard_limit(16 * 1024);

        // 1. Allocate an unrooted 10 KiB StringObject while holding an external clone.
        let s_a = SharedStr::from("x".repeat(10 * 1024).as_str());
        let addr_a = s_a.as_ptr() as usize;
        let _dead = mutator.alloc_string_from_shared(s_a.clone());
        assert!(mutator.heap().is_external_backing_tracked(addr_a));

        // 2. Minor GC sweeps the dead StringObject and untracks `addr_a` even though
        //    our external clone `s_a` keeps `!s_a.is_unique()` once cloned again.
        mutator.collect_minor(0);
        assert!(
            !mutator.heap().is_external_backing_tracked(addr_a),
            "dead StringObject backing must be untracked on Minor GC"
        );

        // 3. Re-importing `s_a` (with `!is_unique()`) MUST charge its 10 KiB again so
        //    a second distinct 10 KiB SharedStr trips the 16 KiB cap.
        let s_a_dup = s_a.clone();
        assert!(!s_a_dup.is_unique());
        let live_a = mutator.alloc_string_from_shared(s_a_dup);
        let _r1 = mutator.push_root(obj_value(live_a));
        drop(s_a);

        let s_b = SharedStr::from("y".repeat(10 * 1024).as_str());
        let _hold_b = s_b.clone();
        assert!(!s_b.is_unique());
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _s2 = mutator.alloc_string_from_shared(s_b);
        }));
        assert!(
            res.is_err(),
            "second distinct cloned 10 KiB SharedStr must be charged and trip the 16 KiB cap"
        );
    }
}
