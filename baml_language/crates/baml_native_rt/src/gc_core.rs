//! Single audited GC-safety core for `baml_native_rt`.
//!
//! Both the standard-library API in the crate root (`Gc`, `Root`, `Ref`,
//! `AsyncCx`, `AsyncGc`, `AsyncRoot`, `Type`) and the user-facing [`crate::api`]
//! (`Baml`, `Handle`, `api::Ref`, `RefMut`, `AsyncBaml`, `Access`, `api::Type`)
//! are thin, zero-cost typed wrappers over the primitives defined here.
//!
//! # Collector Soundness Invariants
//!
//! Every unsafe operation in this module relies on the same five rules of
//! `bex2_runtime`'s moving Stop-The-World collector:
//!
//! 1. **Safepoint exclusion (`&mut` vs `&`)**: The collector can only move heap
//!    objects while the current worker is in `SAFEPOINT_IN_NATIVE` or inside an
//!    allocating/mutating runtime FFI call. All such operations require `&mut`
//!    access to a scope token ([`GcScope`] or [`TableScope`]), which statically
//!    forbids any unrooted [`GcRef`] borrowed from `&self` from remaining alive.
//! 2. **Unrooted borrows (`GcRef<'a>`)**: A [`GcRef`] holds a raw [`RawVal`]
//!    that is live and immovable for `'a`. It is `!Send + !Sync`, `Copy`, and
//!    covariant in `'a`, because only the current thread's `RUNNING` state
//!    prevents collection.
//! 3. **LIFO worker root stack (`GcScope<'s>`, `RootSlot<'s>`, `RootMarkGuard`)**:
//!    Worker-stack roots are pushed above a recorded `mark` and popped back to
//!    `mark` on `Drop` (even on panic unwind). `GcScope<'s>` is `!Send + !Sync`
//!    and **invariant** in `'s`, preventing `RootSlot<'s>` handles from
//!    escaping their owning scope or crossing between scopes.
//! 4. **Async operation root table (`AsyncScope<'s>`, `AsyncSlot<'s>`)**:
//!    Async functions execute in `SAFEPOINT_IN_NATIVE` across `.await` points
//!    and work-stealing. Objects surviving across `.await` live in the
//!    operation's root table, updated in place by the collector, and are valid
//!    until `'s` ends (or explicitly released / popped by [`RootScopeGuard`]).
//! 5. **Strict `IN_NATIVE <-> RUNNING` transition pairing & re-entrancy guard**:
//!    Entering `RUNNING` from an async poll ([`AsyncScope::enter_gc`],
//!    [`AsyncScope::enter_running`], [`AsyncScope::enter_table_access_on`])
//!    always pairs [`ExitNativeGuard`] (outermost, drops *last* to re-enter
//!    `IN_NATIVE`) with [`InAccessGuard`] and any local root-stack guard
//!    (innermost, drops *first* while still in `RUNNING`). [`polling_worker`]
//!    refuses to run while [`InAccessGuard`] is active so a closure holding
//!    `GcRef`s cannot re-entrantly poll another async BAML future and trigger
//!    an `IN_NATIVE` transition underneath live borrows.

use std::{
    cell::Cell,
    ffi::c_void,
    marker::PhantomData,
    sync::Arc,
    task::{Context, Poll},
};

use bex2_heap_types::{MapEntries, ObjectLayout, RustPayloadVTable, SharedValue};

use crate::{
    __glue::{self, RawVal},
    BamlBytes, BamlCtx, BamlStr, BigInt, Ref, TypeKind, ValueKind, ffi,
};

type InvariantLifetime<'s> = fn(&'s ()) -> &'s ();

// ---------------------------------------------------------------------------
// Safepoint & worker-state RAII guards
// ---------------------------------------------------------------------------

thread_local! {
    /// True while the current thread is inside an async-to-sync GC access
    /// window (`AsyncCx::with_gc`, `AsyncBaml::access`, or post-call decoding).
    /// Prevents nested polling of async BAML futures while `RUNNING` with
    /// potentially live [`GcRef`] borrows.
    static IN_ACCESS: Cell<bool> = const { Cell::new(false) };
}

/// Returns the worker context currently polling an async native future on this
/// OS thread, or null if none is active.
#[inline]
pub(crate) fn current_poll_ctx() -> *mut BamlCtx {
    // SAFETY: `bex2_runtime` owns the process-wide TLS poll-ctx slot.
    unsafe { ffi::baml_native_rt_get_poll_ctx().cast::<BamlCtx>() }
}

/// Returns `true` if the BAML task currently polled on this thread has been
/// cancelled, or `false` outside an active poll.
#[inline]
pub(crate) fn is_cancelled_current() -> bool {
    let ctx = current_poll_ctx();
    if ctx.is_null() {
        false
    } else {
        // SAFETY: `ctx` is the active worker currently polling on this thread.
        unsafe { WorkerRoots::new(ctx).is_cancelled() }
    }
}

/// Returns the active polling worker, panicking if called outside an async BAML
/// worker poll or re-entrantly from inside an active GC access closure.
pub(crate) fn polling_worker() -> *mut BamlCtx {
    let ctx = current_poll_ctx();
    assert!(
        !ctx.is_null(),
        "`baml` was used outside the Rust function it belongs to"
    );
    assert!(
        !IN_ACCESS.get(),
        "an async BAML operation cannot run inside `baml.access` or `with_gc`"
    );
    ctx
}

/// RAII guard that swaps the process-wide TLS polling worker context on entry
/// and restores the previous pointer on drop (even on unwind).
pub(crate) struct PollCtxGuard(*mut BamlCtx);

impl PollCtxGuard {
    #[inline]
    pub(crate) fn enter(ctx: *mut BamlCtx) -> Self {
        // SAFETY: `bex2_runtime` owns the process-wide TLS poll-ctx slot.
        let prev = unsafe { ffi::baml_native_rt_swap_poll_ctx(ctx.cast::<c_void>()) };
        Self(prev.cast::<BamlCtx>())
    }
}

impl Drop for PollCtxGuard {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: Restores the previous TLS poll context unconditionally.
        unsafe {
            let _ = ffi::baml_native_rt_swap_poll_ctx(self.0.cast::<c_void>());
        }
    }
}

/// RAII guard that marks the current thread as inside an async-to-sync GC
/// access window so [`polling_worker`] rejects re-entrant async polling.
pub(crate) struct InAccessGuard {
    prev: bool,
}

impl InAccessGuard {
    #[inline]
    pub(crate) fn enter() -> Self {
        let prev = IN_ACCESS.replace(true);
        Self { prev }
    }
}

impl Drop for InAccessGuard {
    #[inline]
    fn drop(&mut self) {
        IN_ACCESS.set(self.prev);
    }
}

/// Unwind-safe RAII guard transitioning `RUNNING -> IN_NATIVE` on creation
/// and `IN_NATIVE -> RUNNING` on drop (`NB-86`).
pub struct NativeGuard {
    ctx: *mut BamlCtx,
}

impl NativeGuard {
    /// Transitions `ctx` from `RUNNING` into `SAFEPOINT_IN_NATIVE`.
    ///
    /// # Safety
    /// `ctx` must be the current OS thread's `RUNNING` worker, and no unrooted
    /// [`GcRef`] borrows into BAML's heap may be accessed until the guard drops.
    #[inline]
    pub unsafe fn enter(ctx: *mut BamlCtx) -> Self {
        unsafe { ffi::baml_native_rt_enter_native(ctx) };
        Self { ctx }
    }
}

impl Drop for NativeGuard {
    #[inline]
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            // SAFETY: Paired with `enter_native` in `NativeGuard::enter`.
            unsafe { ffi::baml_native_rt_exit_native(self.ctx) };
        }
    }
}

/// Unwind-safe RAII guard transitioning `IN_NATIVE -> RUNNING` on creation
/// and `RUNNING -> IN_NATIVE` on drop.
pub(crate) struct ExitNativeGuard {
    ctx: *mut BamlCtx,
}

impl ExitNativeGuard {
    /// Transitions `ctx` from `SAFEPOINT_IN_NATIVE` into `RUNNING`.
    ///
    /// # Safety
    /// `ctx` must be the current OS thread's `IN_NATIVE` worker.
    #[inline]
    pub(crate) unsafe fn enter(ctx: *mut BamlCtx) -> Self {
        unsafe { ffi::baml_native_rt_exit_native(ctx) };
        Self { ctx }
    }
}

impl Drop for ExitNativeGuard {
    #[inline]
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            // SAFETY: Paired with `exit_native` in `ExitNativeGuard::enter`.
            unsafe { ffi::baml_native_rt_enter_native(self.ctx) };
        }
    }
}

/// Unwind-safe RAII guard capturing the current worker root-stack mark on entry
/// and popping all roots pushed since that mark on drop (LIFO invariant).
pub struct RootMarkGuard {
    ctx: *mut BamlCtx,
    mark: usize,
}

impl RootMarkGuard {
    /// Records the current worker root-stack mark. If `ctx` is null, the guard
    /// is a no-op.
    ///
    /// # Safety
    /// If non-null, `ctx` must be the current thread's `RUNNING` worker and no
    /// root pushed while this guard is alive may be read after it drops.
    #[inline]
    pub unsafe fn enter(ctx: *mut BamlCtx) -> Self {
        let mark = if ctx.is_null() {
            0
        } else {
            unsafe { ffi::baml_native_rt_root_mark(ctx) }
        };
        Self { ctx, mark }
    }
}

impl Drop for RootMarkGuard {
    #[inline]
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            // SAFETY: Worker is still `RUNNING`; restores exact LIFO mark.
            unsafe { ffi::baml_native_rt_pop_roots_to(self.ctx, self.mark) };
        }
    }
}

// ---------------------------------------------------------------------------
// Raw worker root stack & unified root table
// ---------------------------------------------------------------------------

/// Copyable handle to the current thread's worker root stack and runtime FFI
/// operations (`!Send + !Sync`).
#[derive(Clone, Copy)]
pub(crate) struct WorkerRoots {
    ctx: *mut BamlCtx,
}

impl WorkerRoots {
    #[inline]
    pub(crate) const fn new(ctx: *mut BamlCtx) -> Self {
        Self { ctx }
    }

    #[inline]
    pub(crate) const fn ctx(self) -> *mut BamlCtx {
        self.ctx
    }

    #[inline]
    pub(crate) unsafe fn mark(self) -> usize {
        unsafe { ffi::baml_native_rt_root_mark(self.ctx) }
    }

    #[inline]
    pub(crate) unsafe fn push(self, raw: RawVal) -> usize {
        unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const raw) }
    }

    #[inline]
    pub(crate) unsafe fn get(self, slot: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(self.ctx, slot, &raw mut out) };
        out
    }

    #[inline]
    pub(crate) unsafe fn set(self, slot: usize, raw: RawVal) {
        unsafe { ffi::baml_native_rt_set_root(self.ctx, slot, &raw const raw) };
    }

    #[inline]
    pub(crate) unsafe fn pop_to(self, mark: usize) {
        unsafe { ffi::baml_native_rt_pop_roots_to(self.ctx, mark) };
    }

    #[inline]
    pub(crate) unsafe fn count_since(self, mark: usize) -> usize {
        unsafe { self.mark() }.saturating_sub(mark)
    }

    #[inline]
    pub(crate) unsafe fn allow_gc(self) {
        unsafe { ffi::baml_native_rt_allow_gc(self.ctx) };
    }

    #[inline]
    pub(crate) unsafe fn should_yield(self) -> bool {
        unsafe { ffi::baml_native_rt_should_yield(self.ctx) != 0 }
    }

    #[inline]
    pub(crate) unsafe fn is_cancelled(self) -> bool {
        unsafe { ffi::baml_native_rt_task_is_cancelled(self.ctx) != 0 }
    }

    #[inline]
    pub(crate) unsafe fn drop_exception(self) -> bool {
        unsafe { ffi::baml_native_rt_drop_exception(self.ctx) != 0 }
    }

    #[inline]
    pub(crate) unsafe fn detach<R>(self, f: impl FnOnce() -> R) -> R {
        let _guard = unsafe { NativeGuard::enter(self.ctx) };
        f()
    }

    // -- Shared allocations --------------------------------------------------

    #[inline]
    pub(crate) unsafe fn alloc_string(self, s: &str) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_string(self.ctx, s.as_ptr(), s.len(), &raw mut out);
        }
        out
    }

    #[inline]
    pub(crate) unsafe fn alloc_bytes(self, bytes: &[u8]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bytes(self.ctx, bytes.as_ptr(), bytes.len(), &raw mut out);
        }
        out
    }

    #[inline]
    pub(crate) unsafe fn alloc_bytes_zeroed(self, len: usize) -> RawVal {
        let mut out = RawVal::NULL;
        let ok = unsafe { ffi::baml_native_rt_bytes_alloc_zeroed(self.ctx, len, &raw mut out) };
        assert!(ok != 0, "cannot allocate {len} bytes");
        out
    }

    #[inline]
    pub(crate) unsafe fn alloc_bigint(self, signed_le_bytes: &[u8]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bigint(
                self.ctx,
                signed_le_bytes.as_ptr(),
                signed_le_bytes.len(),
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub(crate) unsafe fn alloc_tuple(self, elems: &[RawVal]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_typed_tuple(
                self.ctx,
                std::ptr::null(),
                elems.as_ptr(),
                elems.len(),
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub(crate) unsafe fn array_new_typed(self, elem_ty: RawVal, cap: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_array_new_typed(self.ctx, &raw const elem_ty, cap, &raw mut out);
        }
        out
    }

    #[inline]
    pub(crate) unsafe fn map_new_typed(self, key_ty: RawVal, val_ty: RawVal, cap: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_map_new_typed(
                self.ctx,
                &raw const key_ty,
                &raw const val_ty,
                cap,
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub(crate) unsafe fn alloc_rust_object(
        self,
        class: *const u8,
        ty_slot: usize,
        data: *mut c_void,
        vtable: *const RustPayloadVTable,
    ) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_rust_object(
                self.ctx,
                class,
                ty_slot,
                data,
                vtable,
                &raw mut out,
            );
        }
        out
    }

    // -- Shared container mutations on worker root slots ---------------------

    #[inline]
    pub(crate) unsafe fn array_push(self, arr_slot: usize, elem: RawVal) {
        unsafe { ffi::baml_native_rt_array_push(self.ctx, arr_slot, &raw const elem) };
    }

    #[inline]
    pub(crate) unsafe fn array_insert(self, arr_slot: usize, idx: usize, elem: RawVal) -> bool {
        unsafe { ffi::baml_native_rt_array_insert(self.ctx, arr_slot, idx, &raw const elem) != 0 }
    }

    #[inline]
    pub(crate) unsafe fn array_set(self, arr_slot: usize, idx: usize, elem: RawVal) -> bool {
        unsafe { ffi::baml_native_rt_array_set(self.ctx, arr_slot, idx, &raw const elem) != 0 }
    }

    #[inline]
    pub(crate) unsafe fn array_pop(self, arr_slot: usize) -> Option<RawVal> {
        let mut out = RawVal::NULL;
        let ok = unsafe { ffi::baml_native_rt_array_pop(self.ctx, arr_slot, &raw mut out) != 0 };
        ok.then_some(out)
    }

    #[inline]
    pub(crate) unsafe fn array_remove(self, arr_slot: usize, idx: usize) -> Option<RawVal> {
        let mut out = RawVal::NULL;
        let ok =
            unsafe { ffi::baml_native_rt_array_remove(self.ctx, arr_slot, idx, &raw mut out) != 0 };
        ok.then_some(out)
    }

    #[inline]
    pub(crate) unsafe fn array_clear(self, arr_slot: usize) {
        unsafe { ffi::baml_native_rt_array_clear(self.ctx, arr_slot) };
    }

    #[inline]
    pub(crate) unsafe fn map_get(self, map_slot: usize, key: RawVal) -> Option<RawVal> {
        let mut out = RawVal::NULL;
        let ok = unsafe {
            ffi::baml_native_rt_map_get(self.ctx, map_slot, &raw const key, &raw mut out) != 0
        };
        ok.then_some(out)
    }

    #[inline]
    pub(crate) unsafe fn map_set(self, map_slot: usize, key: RawVal, val: RawVal) {
        unsafe {
            ffi::baml_native_rt_map_set(self.ctx, map_slot, &raw const key, &raw const val);
        }
    }

    #[inline]
    pub(crate) unsafe fn map_remove(self, map_slot: usize, key: RawVal) -> Option<RawVal> {
        let mut out = RawVal::NULL;
        let ok = unsafe {
            ffi::baml_native_rt_map_remove(self.ctx, map_slot, &raw const key, &raw mut out) != 0
        };
        ok.then_some(out)
    }

    #[inline]
    pub(crate) unsafe fn map_clear(self, map_slot: usize) {
        unsafe { ffi::baml_native_rt_map_clear(self.ctx, map_slot) };
    }

    #[inline]
    pub(crate) unsafe fn bytes_get(self, bytes_slot: usize, idx: usize) -> Option<u8> {
        let mut out = 0u8;
        let ok =
            unsafe { ffi::baml_native_rt_bytes_get(self.ctx, bytes_slot, idx, &raw mut out) != 0 };
        ok.then_some(out)
    }

    #[inline]
    pub(crate) unsafe fn bytes_set(self, bytes_slot: usize, idx: usize, byte: u8) -> bool {
        unsafe { ffi::baml_native_rt_bytes_set(self.ctx, bytes_slot, idx, byte) != 0 }
    }

    #[inline]
    pub(crate) unsafe fn bytes_write_at(
        self,
        bytes_slot: usize,
        offset: usize,
        bytes: &[u8],
    ) -> bool {
        unsafe {
            ffi::baml_native_rt_bytes_write_at(
                self.ctx,
                bytes_slot,
                offset,
                bytes.as_ptr(),
                bytes.len(),
            ) != 0
        }
    }

    // -- Shared runtime Type operations on worker root slots -----------------

    #[inline]
    pub(crate) unsafe fn type_kind(self, ty_slot: usize) -> TypeKind {
        TypeKind::from_u8(unsafe { ffi::baml_native_rt_type_kind(self.ctx, ty_slot) })
    }

    #[inline]
    pub(crate) unsafe fn type_display(self, ty_slot: usize) -> String {
        unsafe { __glue::type_display(self.ctx, ty_slot) }
    }

    #[inline]
    pub(crate) unsafe fn value_is_type(self, val_slot: usize, ty_slot: usize) -> bool {
        unsafe { ffi::baml_native_rt_value_is_type(self.ctx, val_slot, ty_slot) != 0 }
    }

    #[inline]
    pub(crate) unsafe fn type_array_elem(self, ty_slot: usize) -> Option<usize> {
        let mut out_slot = 0usize;
        let ok = unsafe {
            ffi::baml_native_rt_type_array_elem(self.ctx, ty_slot, &raw mut out_slot) != 0
        };
        ok.then_some(out_slot)
    }

    #[inline]
    pub(crate) unsafe fn type_map_kv(self, ty_slot: usize) -> Option<(usize, usize)> {
        let mut k_slot = 0usize;
        let mut v_slot = 0usize;
        let ok = unsafe {
            ffi::baml_native_rt_type_map_kv(self.ctx, ty_slot, &raw mut k_slot, &raw mut v_slot)
                != 0
        };
        ok.then_some((k_slot, v_slot))
    }

    #[inline]
    pub(crate) unsafe fn type_of(self, val_slot: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_type_of(self.ctx, val_slot, &raw mut out) };
        out
    }

    #[inline]
    pub(crate) unsafe fn type_part(self, ty_slot: usize, part: u8, index: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_type_part(self.ctx, ty_slot, part, index, &raw mut out) };
        out
    }

    #[inline]
    pub(crate) unsafe fn type_literal(self, val_slot: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_type_literal(self.ctx, val_slot, &raw mut out) };
        out
    }
}

/// Unified table of GC roots: either the worker's root stack (`op` is null) or
/// an async operation's root table (`op` is non-null), which stays valid across
/// `.await` points and thread migrations.
#[derive(Clone, Copy)]
pub(crate) struct RootTable {
    ctx: *mut BamlCtx,
    /// Null for the worker's root stack; non-null for an async op's root table.
    op: *mut c_void,
}

impl RootTable {
    #[inline]
    pub(crate) const fn worker(ctx: *mut BamlCtx) -> Self {
        Self {
            ctx,
            op: std::ptr::null_mut(),
        }
    }

    #[inline]
    pub(crate) const fn async_op(ctx: *mut BamlCtx, op: *mut c_void) -> Self {
        Self { ctx, op }
    }

    #[inline]
    pub(crate) const fn ctx(self) -> *mut BamlCtx {
        self.ctx
    }

    #[inline]
    pub(crate) const fn worker_roots(self) -> WorkerRoots {
        WorkerRoots::new(self.ctx)
    }

    /// Pushes `raw` into this root table (never triggers GC).
    #[inline]
    pub(crate) unsafe fn push(self, raw: RawVal) -> u32 {
        if self.op.is_null() {
            let slot = unsafe { self.worker_roots().push(raw) };
            u32::try_from(slot).expect("too many BAML handles")
        } else {
            unsafe { ffi::baml_native_rt_async_root_push(self.op, &raw const raw) }
        }
    }

    /// Reads the current (possibly GC-relocated) value at `slot`.
    #[inline]
    pub(crate) unsafe fn get(self, slot: u32) -> RawVal {
        if self.op.is_null() {
            return unsafe { self.worker_roots().get(slot as usize) };
        }
        let mut raw = RawVal::NULL;
        unsafe { ffi::baml_native_rt_async_root_get(self.op, slot, &raw mut raw) };
        raw
    }

    /// Runs `f` with a worker root-stack slot containing the object at `slot`,
    /// popping any temporary worker roots on return or unwind.
    #[inline]
    pub(crate) unsafe fn with_worker_slot<R>(self, slot: u32, f: impl FnOnce(usize) -> R) -> R {
        let _guard = unsafe { RootMarkGuard::enter(self.ctx) };
        let worker_slot = if self.op.is_null() {
            slot as usize
        } else {
            unsafe { self.worker_roots().push(self.get(slot)) }
        };
        f(worker_slot)
    }

    /// Begins a nested LIFO scope on this root table (worker stack or async op).
    #[inline]
    pub(crate) unsafe fn begin_scope(self) -> RootScopeGuard {
        let outer = if self.op.is_null() {
            unsafe { self.worker_roots().mark() }
        } else {
            unsafe { ffi::baml_native_rt_async_scope_begin(self.op) as usize }
        };
        RootScopeGuard { table: self, outer }
    }

    /// Frees an async root slot for reuse.
    ///
    /// # Safety
    /// `self.is_async()` must be true, `slot` must belong to this operation,
    /// and the worker must be `RUNNING`.
    #[inline]
    pub(crate) unsafe fn free_async_slot(self, slot: u32) {
        debug_assert!(!self.op.is_null());
        unsafe { ffi::baml_native_rt_async_root_free(self.op, slot) };
    }

    /// Reads an async root slot and immediately releases it so loops of calls
    /// do not grow the async root table.
    ///
    /// # Safety
    /// As for [`Self::free_async_slot`]; nothing may trigger GC before the
    /// caller roots or consumes the returned `RawVal`.
    #[inline]
    pub(crate) unsafe fn take_async_slot(self, slot: u32) -> RawVal {
        unsafe {
            let raw = self.get(slot);
            self.free_async_slot(slot);
            raw
        }
    }

    /// Returns the unique operation id if this table belongs to an async op.
    #[inline]
    pub(crate) unsafe fn async_id(self) -> Option<u64> {
        (!self.op.is_null()).then(|| unsafe { ffi::baml_native_rt_async_id(self.op) })
    }

    #[inline]
    pub(crate) unsafe fn allow_gc(self) {
        unsafe { self.worker_roots().allow_gc() };
    }

    // -- Unified runtime Type operations over `RootTable` --------------------

    #[inline]
    pub(crate) unsafe fn type_kind(self, slot: u32) -> TypeKind {
        unsafe { self.with_worker_slot(slot, |w| self.worker_roots().type_kind(w)) }
    }

    #[inline]
    pub(crate) unsafe fn type_display(self, slot: u32) -> String {
        unsafe { self.with_worker_slot(slot, |w| self.worker_roots().type_display(w)) }
    }

    #[inline]
    pub(crate) unsafe fn value_is_type(self, val_slot: u32, ty_slot: u32) -> bool {
        unsafe {
            self.with_worker_slot(ty_slot, |ty_w| {
                let val_w = self.worker_roots().push(self.get(val_slot));
                self.worker_roots().value_is_type(val_w, ty_w)
            })
        }
    }

    #[inline]
    pub(crate) unsafe fn type_array_elem(self, slot: u32) -> Option<u32> {
        // SAFETY: The raw type value is read before `with_worker_slot` pops its
        // `RootMarkGuard`; popping roots never triggers GC before `self.push`.
        let raw = unsafe {
            self.with_worker_slot(slot, |w| {
                self.worker_roots()
                    .type_array_elem(w)
                    .map(|item_w| self.worker_roots().get(item_w))
            })
        }?;
        Some(unsafe { self.push(raw) })
    }

    #[inline]
    pub(crate) unsafe fn type_map_kv(self, slot: u32) -> Option<(u32, u32)> {
        // SAFETY: Both raw type values are read before `with_worker_slot` pops
        // its `RootMarkGuard`; neither popping nor `self.push` triggers GC.
        let (raw_k, raw_v) = unsafe {
            self.with_worker_slot(slot, |w| {
                self.worker_roots()
                    .type_map_kv(w)
                    .map(|(kw, vw)| (self.worker_roots().get(kw), self.worker_roots().get(vw)))
            })
        }?;
        Some(unsafe { (self.push(raw_k), self.push(raw_v)) })
    }
}

/// Unwind-safe RAII scope guard for either a worker root stack or an async
/// operation root table.
pub(crate) struct RootScopeGuard {
    table: RootTable,
    outer: usize,
}

impl Drop for RootScopeGuard {
    fn drop(&mut self) {
        if self.table.op.is_null() {
            // SAFETY: Paired with `root_mark` in `RootTable::begin_scope`.
            unsafe { self.table.worker_roots().pop_to(self.outer) };
        } else {
            let outer = u32::try_from(self.outer).expect("it came from `begin`");
            // SAFETY: Paired with `async_scope_begin` in `RootTable::begin_scope`.
            unsafe { ffi::baml_native_rt_async_scope_end(self.table.op, outer) };
        }
    }
}

// ---------------------------------------------------------------------------
// Core slot handles: `RootSlot`, `AsyncSlot`, `TableSlot`
// ---------------------------------------------------------------------------

/// A slot on the worker's LIFO root stack, bound to scope `'s`.
///
/// `!Send + !Sync`, covariant in `'s`. Internally `Copy` so copyable facades
/// (`Type<'s>`) can copy it while owning facades (`Root<'s, M>`, builders) stay
/// move-only.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RootSlot<'s> {
    slot: usize,
    _marker: PhantomData<(*mut (), &'s ())>,
}

impl RootSlot<'_> {
    #[inline]
    pub(crate) const fn from_raw(slot: usize) -> Self {
        Self {
            slot,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn raw(self) -> usize {
        self.slot
    }
}

/// A slot in an async operation's root table, bound to operation scope `'s`.
///
/// `Send + Sync`, covariant in `'s`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AsyncSlot<'s> {
    slot: u32,
    _marker: PhantomData<&'s ()>,
}

impl AsyncSlot<'_> {
    #[inline]
    pub(crate) const fn from_raw(slot: u32) -> Self {
        Self {
            slot,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn raw(self) -> u32 {
        self.slot
    }
}

/// A slot in a [`RootTable`] (worker stack or async op), bound to scope `'s`.
///
/// `Send + Sync + Copy`, covariant in `'s`. Cannot be dereferenced without a
/// `!Send` [`TableScope`], so copying or carrying a `TableSlot` across threads
/// cannot race with the collector.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TableSlot<'s> {
    slot: u32,
    _marker: PhantomData<&'s ()>,
}

impl TableSlot<'_> {
    #[inline]
    pub(crate) const fn from_raw(slot: u32) -> Self {
        Self {
            slot,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn raw(self) -> u32 {
        self.slot
    }
}

// ---------------------------------------------------------------------------
// Core borrowed heap reference (`GcRef<'a>`)
// ---------------------------------------------------------------------------

/// An unrooted borrowed view of a live BAML value that stays immovable for `'a`.
///
/// `!Send + !Sync`, `Copy`, covariant in `'a`, `#[repr(transparent)]` over
/// [`RawVal`]. Backs both crate-root [`Ref<'a, M>`] and [`crate::api::Ref`].
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct GcRef<'a> {
    raw: RawVal,
    /// Not `Send` or `Sync`: the collector only knows the current thread holds
    /// a live borrow.
    _scope: PhantomData<&'a *const ()>,
}

/// Layout-checked classification of a borrowed BAML `json` value.
pub(crate) enum JsonKind<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    BigInt(BigInt),
    String(GcRef<'a>),
    List(GcRef<'a>),
    Map(GcRef<'a>),
}

impl<'a> GcRef<'a> {
    /// Wraps a raw value that is proven live and immovable for `'a`.
    ///
    /// # Safety
    /// `raw` must be a valid BAML value, and the collector must not run while
    /// `'a` is alive.
    #[inline]
    pub(crate) const unsafe fn from_raw(raw: RawVal) -> Self {
        Self {
            raw,
            _scope: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn raw(self) -> RawVal {
        self.raw
    }

    #[inline]
    pub(crate) fn is_null(self) -> bool {
        self.raw.is_null()
    }

    #[inline]
    pub(crate) fn as_bool(self) -> Option<bool> {
        self.raw.as_boolean()
    }

    #[inline]
    pub(crate) fn as_int(self) -> Option<i64> {
        self.raw.as_int()
    }

    #[inline]
    pub(crate) fn as_float(self) -> Option<f64> {
        self.raw.as_float()
    }

    #[inline]
    pub(crate) fn layout(self) -> Option<ObjectLayout> {
        __glue::value_layout(self.raw)
    }

    #[inline]
    pub(crate) fn is_string(self) -> bool {
        is_string_raw(self.raw)
    }

    #[inline]
    pub(crate) fn identity_addr(self) -> Option<usize> {
        self.raw.as_ptr().map(|p| p.addr().as_ptr() as usize)
    }

    /// Borrows a string object in place for `'a`.
    ///
    /// # Safety
    /// `self` must be a BAML string object.
    #[inline]
    pub(crate) unsafe fn as_str(self) -> &'a str {
        unsafe { __glue::borrow_str(self.raw) }
    }

    /// Snapshots a string object into an owned, refcounted/inline [`BamlStr`].
    ///
    /// # Safety
    /// `self` must be a BAML string object.
    #[inline]
    pub(crate) unsafe fn keep_str(self) -> BamlStr {
        unsafe { __glue::snapshot_str_lease(self.raw) }
    }

    /// Shares the backing buffer of a `uint8array` object as [`BamlBytes`].
    ///
    /// # Safety
    /// `self` must be a BAML `uint8array` object.
    #[inline]
    pub(crate) unsafe fn as_bytes(self) -> BamlBytes {
        unsafe { __glue::borrow_bytes(self.raw) }
    }

    /// Copies the little-endian two's-complement bytes of a `bigint` or `int`.
    ///
    /// # Safety
    /// `self` must be a BAML `bigint` or `int`.
    #[inline]
    pub(crate) unsafe fn bigint_le_bytes(self) -> Vec<u8> {
        unsafe { __glue::read_bigint_le_bytes(self.raw) }
    }

    /// # Safety
    /// `self` must be a BAML array object.
    #[inline]
    pub(crate) unsafe fn array_len(self) -> usize {
        unsafe { __glue::array_len(self.raw) }
    }

    /// # Safety
    /// `self` must be a BAML array object.
    #[inline]
    pub(crate) unsafe fn array_get(self, idx: usize) -> Option<Self> {
        unsafe { __glue::array_get(self.raw, idx).map(|raw| Self::from_raw(raw)) }
    }

    /// # Safety
    /// `self` must be a BAML array object.
    #[inline]
    pub(crate) unsafe fn array_items(self) -> (*const SharedValue, usize) {
        unsafe { __glue::array_items(self.raw) }
    }

    /// # Safety
    /// `self` must be a BAML map object.
    #[inline]
    pub(crate) unsafe fn map_len(self) -> usize {
        unsafe { __glue::map_len(self.raw) }
    }

    /// # Safety
    /// `self` must be a BAML map object.
    #[inline]
    pub(crate) unsafe fn map_entries(self) -> MapEntries {
        unsafe { __glue::map_entries(self.raw) }
    }

    /// Looks up a string key in a BAML map without allocating or triggering GC.
    ///
    /// # Safety
    /// `self` must be a BAML map object.
    #[inline]
    pub(crate) unsafe fn map_get_str(self, key: &str) -> Option<Self> {
        let raw = self.raw;
        let mut value = RawVal::NULL;
        let found = unsafe {
            ffi::baml_native_rt_map_get_str(&raw const raw, key.as_ptr(), key.len(), &raw mut value)
        };
        (found != 0).then(|| unsafe { Self::from_raw(value) })
    }

    /// # Safety
    /// `self` must be a BAML tuple object.
    #[inline]
    pub(crate) unsafe fn tuple_len(self) -> usize {
        unsafe { __glue::tuple_len(self.raw) }
    }

    /// # Safety
    /// `self` must be a BAML tuple object.
    #[inline]
    pub(crate) unsafe fn tuple_get(self, idx: usize) -> Option<Self> {
        unsafe { __glue::tuple_get_opt(self.raw, idx).map(|raw| Self::from_raw(raw)) }
    }

    /// # Safety
    /// `self` must be a BAML class instance with at least `idx + 1` fields.
    #[inline]
    pub(crate) unsafe fn instance_field(self, idx: usize) -> Self {
        unsafe { Self::from_raw(__glue::instance_get_field(self.raw, idx)) }
    }

    /// Returns `(package_name, namespace_path, class_name)` if `self` is a
    /// BAML class instance.
    #[inline]
    pub(crate) fn instance_class_info(self) -> Option<(&'a str, Option<&'a str>, &'a str)> {
        // SAFETY: `self` is a live value for `'a`; `instance_class_info` checks
        // `ObjectLayout::Instance` before dereferencing.
        unsafe { __glue::instance_class_info(self.raw) }
    }

    /// Shares the `Arc<T>` backing a `rust class` instance (type-checked).
    ///
    /// # Safety
    /// `self` must be a `rust class` instance backed by `T`.
    #[inline]
    pub(crate) unsafe fn rust_arc<T: Send + Sync + 'static>(self) -> Arc<T> {
        unsafe { __glue::share_rust_class::<T>(self.raw) }
    }

    /// Classifies `self` dynamically across all BAML runtime value kinds.
    #[inline]
    pub(crate) fn classify_value(self) -> ValueKind<'a> {
        if self.raw.is_null() {
            return ValueKind::Null;
        }
        if let Some(b) = self.raw.as_boolean() {
            return ValueKind::Bool(b);
        }
        if let Some(i) = self.raw.as_int() {
            return ValueKind::Int(i);
        }
        if let Some(f) = self.raw.as_float() {
            return ValueKind::Float(f);
        }
        // SAFETY: `self` is live and immovable for `'a`, and each branch checks
        // its exact `ObjectLayout` before reading.
        unsafe {
            match self.layout() {
                Some(
                    ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice,
                ) => ValueKind::Str(self.as_str()),
                Some(ObjectLayout::Bytes) => ValueKind::Bytes(self.as_bytes()),
                Some(ObjectLayout::BigInt) => ValueKind::Bigint(Ref::from_core(self)),
                Some(ObjectLayout::Array) => ValueKind::Array(Ref::from_core(self)),
                Some(ObjectLayout::Map) => ValueKind::Map(Ref::from_core(self)),
                Some(ObjectLayout::Tuple) => ValueKind::Tuple(Ref::from_core(self)),
                Some(ObjectLayout::Instance) => ValueKind::Instance(Ref::from_core(self)),
                Some(ObjectLayout::EnumVariant) => {
                    ValueKind::EnumVariant(__glue::enum_discriminant(self.raw))
                }
                Some(
                    ObjectLayout::RawFunction
                    | ObjectLayout::Closure
                    | ObjectLayout::BoundMethod
                    | ObjectLayout::RealizedFunction
                    | ObjectLayout::HostClosure,
                ) => ValueKind::Func,
                Some(ObjectLayout::Type) => ValueKind::Type,
                _ => ValueKind::Other,
            }
        }
    }

    /// Classifies `self` as a BAML `json` value, returning `None` if its layout
    /// is not a valid JSON value kind.
    #[inline]
    pub(crate) fn classify_json(self) -> Option<JsonKind<'a>> {
        if self.raw.is_null() {
            return Some(JsonKind::Null);
        }
        if let Some(b) = self.raw.as_boolean() {
            return Some(JsonKind::Bool(b));
        }
        if let Some(i) = self.raw.as_int() {
            return Some(JsonKind::Int(i));
        }
        if let Some(f) = self.raw.as_float() {
            return Some(JsonKind::Float(f));
        }
        // SAFETY: `self` is live and immovable for `'a`, and layout is checked.
        unsafe {
            match self.layout() {
                Some(
                    ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice,
                ) => Some(JsonKind::String(self)),
                Some(ObjectLayout::BigInt) => {
                    Some(JsonKind::BigInt(BigInt(self.bigint_le_bytes())))
                }
                Some(ObjectLayout::Array) => Some(JsonKind::List(self)),
                Some(ObjectLayout::Map) => Some(JsonKind::Map(self)),
                _ => None,
            }
        }
    }
}

/// Returns `true` if `raw` is any BAML string representation.
#[inline]
pub(crate) fn is_string_raw(raw: RawVal) -> bool {
    matches!(
        __glue::value_layout(raw),
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
    )
}

/// Returns `true` if `raw` has the given heap [`ObjectLayout`].
#[inline]
pub(crate) fn has_layout_raw(raw: RawVal, layout: ObjectLayout) -> bool {
    __glue::value_layout(raw) == Some(layout)
}

// ---------------------------------------------------------------------------
// Safepoint-scoped borrow tokens (`GcScope<'s>`, `TableScope<'s>`)
// ---------------------------------------------------------------------------

/// Owning worker-stack GC scope token (`!Send + !Sync`, invariant in `'s`).
///
/// Pops all worker roots pushed above `mark` on `Drop` (LIFO invariant).
/// Backs crate-root [`crate::Gc<'s>`].
pub(crate) struct GcScope<'s> {
    roots: WorkerRoots,
    mark: usize,
    _inv: PhantomData<*mut &'s ()>,
}

impl Drop for GcScope<'_> {
    #[inline]
    fn drop(&mut self) {
        if !self.roots.ctx().is_null() {
            // SAFETY: Worker is still `RUNNING`; pops all roots pushed in `'s`.
            unsafe { self.roots.pop_to(self.mark) };
        }
    }
}

impl<'s> GcScope<'s> {
    /// Opens a new LIFO worker root scope on `ctx`.
    ///
    /// # Safety
    /// `ctx` must be the current OS thread's `RUNNING` worker, and `'s` must
    /// not outlive the returned `GcScope`.
    #[inline]
    pub(crate) unsafe fn enter(ctx: *mut BamlCtx) -> Self {
        let roots = WorkerRoots::new(ctx);
        let mark = unsafe { roots.mark() };
        Self {
            roots,
            mark,
            _inv: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn roots(&self) -> WorkerRoots {
        self.roots
    }

    #[inline]
    pub(crate) const fn ctx(&self) -> *mut BamlCtx {
        self.roots.ctx()
    }

    #[inline]
    pub(crate) fn root_count(&self) -> usize {
        // SAFETY: `self` proves the worker is `RUNNING`.
        unsafe { self.roots.count_since(self.mark) }
    }

    /// Pushes `raw` onto this scope's worker root stack.
    #[inline]
    pub(crate) fn push(&mut self, raw: RawVal) -> RootSlot<'s> {
        // SAFETY: Worker is `RUNNING`; the pushed slot lives until `self` drops.
        RootSlot::from_raw(unsafe { self.roots.push(raw) })
    }

    /// Pushes `raw` onto the worker root stack with shared `&self` access.
    ///
    /// Pushing a root never triggers GC or moves objects, so existing `GcRef`s
    /// remain valid. Used by `__glue::root_type(&Gc, ...)`.
    #[inline]
    pub(crate) fn push_non_collecting(&self, raw: RawVal) -> RootSlot<'s> {
        // SAFETY: Pushing a root cannot trigger collection; slot lives until `self` drops.
        RootSlot::from_raw(unsafe { self.roots.push(raw) })
    }

    /// Reads the raw value from a root slot owned by this (or an enclosing) scope.
    #[inline]
    pub(crate) fn get_raw(&self, slot: RootSlot<'_>) -> RawVal {
        // SAFETY: `slot` is live in this or an enclosing scope, and `&self`
        // prevents collection while the caller holds it.
        unsafe { self.roots.get(slot.raw()) }
    }

    /// Borrows the heap value in `slot` for the duration of `&self`.
    #[inline]
    pub(crate) fn get(&self, slot: RootSlot<'_>) -> GcRef<'_> {
        // SAFETY: `slot` is live and `&self` prevents collector invocation.
        unsafe { GcRef::from_raw(self.get_raw(slot)) }
    }

    /// Returns `true` if the active BAML task on this worker has been cancelled.
    #[inline]
    pub(crate) fn is_cancelled(&self) -> bool {
        // SAFETY: `self` proves `ctx` is the active `RUNNING` worker.
        unsafe { self.roots.is_cancelled() }
    }

    /// Detaches the worker into `SAFEPOINT_IN_NATIVE` for blocking/CPU work.
    #[inline]
    pub(crate) fn detach<R>(&mut self, f: impl FnOnce() -> R) -> R {
        // SAFETY: `&mut self` proves no `GcRef` is alive on this thread.
        unsafe { self.roots.detach(f) }
    }

    /// Runs `f` in a nested LIFO scope, preserving only the returned root slot
    /// in the outer `'s` scope.
    #[inline]
    pub(crate) fn scoped(
        &mut self,
        f: impl for<'sub> FnOnce(&mut GcScope<'sub>) -> RootSlot<'sub>,
    ) -> RootSlot<'s> {
        // Reserve the outer slot before opening the nested scope so popping
        // the inner scope leaves `out_slot` intact (even on unwind).
        let out_slot = unsafe { self.roots.push(RawVal::NULL) };
        let val = {
            let mut sub = unsafe { GcScope::enter(self.roots.ctx()) };
            let res = f(&mut sub);
            sub.get_raw(res)
            // `sub` drops here, popping all inner roots in LIFO order.
        };
        // SAFETY: Popping roots never triggers GC, so `val` is still valid.
        unsafe { self.roots.set(out_slot, val) };
        RootSlot::from_raw(out_slot)
    }

    /// Runs fallible work in a nested LIFO scope and reclaims every temporary
    /// root on exit (or unwind).
    #[inline]
    pub(crate) fn try_scoped_unit<E>(
        &mut self,
        f: impl for<'sub> FnOnce(&mut GcScope<'sub>) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut sub = unsafe { GcScope::enter(self.roots.ctx()) };
        f(&mut sub)
    }
}

/// Borrowed table-backed GC scope token (`!Send + !Sync`, invariant in `'s`).
///
/// Unlike [`GcScope`], `TableScope` does not own a `Drop` mark itself; the
/// enclosing runtime entry (`catch_sync`, `Access::poll`, or `scoped`) owns the
/// [`RootScopeGuard`]. Backs [`crate::api::Baml<'s>`].
#[repr(transparent)]
pub(crate) struct TableScope<'s> {
    table: RootTable,
    _inv: PhantomData<InvariantLifetime<'s>>,
}

impl<'s> TableScope<'s> {
    /// Creates a table-backed GC scope for `'s`.
    ///
    /// # Safety
    /// `table.ctx()` must be the current thread's `RUNNING` worker, and `'s`
    /// must end before the entries added to `table` are released.
    #[inline]
    pub(crate) const unsafe fn new(table: RootTable) -> Self {
        Self {
            table,
            _inv: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn table(&self) -> RootTable {
        self.table
    }

    /// Opens `slot` for in-place reading until `&self` ends.
    #[inline]
    pub(crate) fn get(&self, slot: TableSlot<'_>) -> GcRef<'_> {
        // SAFETY: `slot` is live in `self.table`, and `&self` prevents any
        // collector-triggering `&mut self` operation.
        unsafe { GcRef::from_raw(self.table.get(slot.raw())) }
    }

    /// Promotes a live [`GcRef`] into a rooted [`TableSlot<'s>`].
    #[inline]
    pub(crate) fn hold(&self, value: GcRef<'_>) -> TableSlot<'s> {
        // SAFETY: `value` is a live value and pushing a root never collects.
        TableSlot::from_raw(unsafe { self.table.push(value.raw()) })
    }

    /// Runs `create` (which may allocate and trigger GC) and roots its result.
    ///
    /// # Safety
    /// `create` must return a valid live `RawVal`.
    #[inline]
    pub(crate) unsafe fn hold_new(
        &mut self,
        create: impl FnOnce(RootTable) -> RawVal,
    ) -> TableSlot<'s> {
        let raw = create(self.table);
        TableSlot::from_raw(unsafe { self.table.push(raw) })
    }

    /// Yields to the collector if a collection is waiting.
    #[inline]
    pub(crate) fn allow_gc(&mut self) {
        // SAFETY: `&mut self` statically excludes all live `GcRef`s.
        unsafe { self.table.allow_gc() };
    }

    /// Runs `f` in a nested LIFO scope on `self.table` and releases every handle
    /// created inside except the returned one.
    #[inline]
    pub(crate) fn scoped(
        &mut self,
        f: impl for<'sub> FnOnce(&mut TableScope<'sub>) -> TableSlot<'sub>,
    ) -> TableSlot<'s> {
        // SAFETY: `'sub` ends with the block, so all inner entries are released
        // before re-rooting `raw`, and popping roots never triggers GC.
        unsafe {
            let raw = {
                let _guard = self.table.begin_scope();
                let mut sub = TableScope::new(self.table);
                let result = f(&mut sub);
                self.table.get(result.raw())
            };
            TableSlot::from_raw(self.table.push(raw))
        }
    }
}

// ---------------------------------------------------------------------------
// Async operation scope & safepoint bridge
// ---------------------------------------------------------------------------

/// Handle to an async native operation's root table (`Send + Sync`, invariant
/// in `'s`).
///
/// Backs both crate-root [`crate::AsyncCx<'s>`] and [`crate::api::AsyncBaml<'s>`].
pub(crate) struct AsyncScope<'s> {
    /// Stored as `usize` because raw pointers are not `Send`.
    op_ptr: usize,
    _inv: PhantomData<InvariantLifetime<'s>>,
}

impl<'s> AsyncScope<'s> {
    /// Wraps an async operation pointer that outlives `'s`.
    ///
    /// # Safety
    /// `op_ptr` must be a live runtime async operation handle valid for `'s`.
    #[inline]
    pub(crate) const unsafe fn new(op_ptr: usize) -> Self {
        Self {
            op_ptr,
            _inv: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn op_ptr(&self) -> usize {
        self.op_ptr
    }

    #[inline]
    pub(crate) const fn op_raw(&self) -> *mut c_void {
        self.op_ptr as *mut c_void
    }

    #[inline]
    pub(crate) const fn root_table(&self, ctx: *mut BamlCtx) -> RootTable {
        RootTable::async_op(ctx, self.op_raw())
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(crate) fn is_cancelled(&self) -> bool {
        is_cancelled_current()
    }

    /// Pushes `raw` into this async operation's root table.
    ///
    /// # Safety
    /// The current thread must be `RUNNING` (or in async startup before the
    /// first poll) so no concurrent STW GC is tracing this table.
    #[inline]
    pub(crate) unsafe fn push_root(&self, raw: RawVal) -> AsyncSlot<'s> {
        let slot = unsafe { ffi::baml_native_rt_async_root_push(self.op_raw(), &raw const raw) };
        AsyncSlot::from_raw(slot)
    }

    /// Reads the value at `slot` in this async operation's root table.
    ///
    /// # Safety
    /// The current worker must be `RUNNING` and `slot` must belong to this op.
    #[inline]
    pub(crate) unsafe fn get_root(&self, slot: AsyncSlot<'_>) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_async_root_get(self.op_raw(), slot.raw(), &raw mut out) };
        out
    }

    /// Transitions the polling worker from `IN_NATIVE` to `RUNNING`, guards
    /// against re-entrant polling, opens a LIFO [`AsyncGcScope<'s, 'gc>`], runs
    /// `f`, pops all local `'gc` roots while still `RUNNING`, and restores
    /// `IN_NATIVE` unconditionally on return or unwind.
    #[inline]
    pub(crate) fn enter_gc<R>(
        &mut self,
        f: impl for<'gc> FnOnce(&mut AsyncGcScope<'s, 'gc>) -> R,
    ) -> R {
        let ctx = polling_worker();
        // Drop order (reverse of declaration):
        //   1. `agc` drops FIRST (pops local worker roots while still `RUNNING`).
        //   2. `_in_access` drops SECOND (clears `IN_ACCESS` TLS flag).
        //   3. `_reenter_native` drops THIRD (transitions `RUNNING -> IN_NATIVE`).
        let _reenter_native = unsafe { ExitNativeGuard::enter(ctx) };
        let _in_access = InAccessGuard::enter();
        let mut agc = AsyncGcScope {
            gc: unsafe { GcScope::enter(ctx) },
            op_ptr: self.op_raw(),
            _brand: PhantomData,
        };
        f(&mut agc)
    }

    /// Transitions the polling worker from `IN_NATIVE` to `RUNNING` (without
    /// opening a nested worker root mark), runs `f` with this operation's
    /// [`RootTable`], and restores `IN_NATIVE` on return or unwind.
    #[inline]
    pub(crate) fn enter_running<R>(&mut self, f: impl FnOnce(RootTable) -> R) -> R {
        let ctx = polling_worker();
        let table = self.root_table(ctx);
        let _reenter_native = unsafe { ExitNativeGuard::enter(ctx) };
        let _in_access = InAccessGuard::enter();
        f(table)
    }

    /// Enters `RUNNING` on the already-validated polling worker `ctx`, opens a
    /// [`RootMarkGuard`] and [`InAccessGuard`], and runs `f` with a
    /// [`TableScope<'s>`].
    ///
    /// # Safety
    /// `ctx` must have come from [`polling_worker`] in the current poll.
    #[inline]
    pub(crate) unsafe fn enter_table_access_on<R>(
        &mut self,
        ctx: *mut BamlCtx,
        f: impl FnOnce(&mut TableScope<'s>) -> R,
    ) -> R {
        // Drop order (reverse of declaration):
        //   1. `_in_access` drops FIRST.
        //   2. `_guard` drops SECOND (pops temporary worker roots in `RUNNING`).
        //   3. `_reenter_native` drops THIRD (transitions `RUNNING -> IN_NATIVE`).
        let _reenter_native = unsafe { ExitNativeGuard::enter(ctx) };
        let _guard = unsafe { RootMarkGuard::enter(ctx) };
        let _in_access = InAccessGuard::enter();
        let mut scope = unsafe { TableScope::new(self.root_table(ctx)) };
        f(&mut scope)
    }
}

/// Synchronous GC scope yielded inside [`AsyncScope::enter_gc`] (`!Send + !Sync`,
/// invariant in both `'s` and `'gc`).
///
/// Backs crate-root [`crate::AsyncGc<'s, 'gc>`].
pub(crate) struct AsyncGcScope<'s, 'gc> {
    gc: GcScope<'gc>,
    op_ptr: *mut c_void,
    _brand: PhantomData<InvariantLifetime<'s>>,
}

impl<'s, 'gc> AsyncGcScope<'s, 'gc> {
    #[inline]
    pub(crate) const fn gc(&self) -> &GcScope<'gc> {
        &self.gc
    }

    #[inline]
    pub(crate) const fn gc_mut(&mut self) -> &mut GcScope<'gc> {
        &mut self.gc
    }

    #[inline]
    pub(crate) fn get_raw(&self, slot: AsyncSlot<'s>) -> RawVal {
        let mut out = RawVal::NULL;
        // SAFETY: Worker is `RUNNING`, `slot` belongs to this op.
        unsafe { ffi::baml_native_rt_async_root_get(self.op_ptr, slot.raw(), &raw mut out) };
        out
    }

    #[inline]
    pub(crate) fn borrow(&self, slot: AsyncSlot<'s>) -> GcRef<'_> {
        // SAFETY: Worker is `RUNNING` and `&self` prevents collector invocation.
        unsafe { GcRef::from_raw(self.get_raw(slot)) }
    }

    /// Copies an async root into a local `'gc` worker-stack slot.
    #[inline]
    pub(crate) fn local(&mut self, slot: AsyncSlot<'s>) -> RootSlot<'gc> {
        let raw = self.get_raw(slot);
        self.gc.push(raw)
    }

    /// Promotes a local `'gc` worker-stack slot into an async-op [`AsyncSlot<'s>`].
    #[inline]
    pub(crate) fn promote(&mut self, local: RootSlot<'gc>) -> AsyncSlot<'s> {
        let raw = self.gc.get_raw(local);
        // SAFETY: Worker is `RUNNING`; `op_ptr` is this operation's table.
        let slot = unsafe { ffi::baml_native_rt_async_root_push(self.op_ptr, &raw const raw) };
        AsyncSlot::from_raw(slot)
    }

    /// Releases an async-op slot for reuse.
    #[inline]
    pub(crate) fn release(&mut self, slot: AsyncSlot<'s>) {
        // SAFETY: `slot` belongs to this operation and the worker is `RUNNING`.
        unsafe { ffi::baml_native_rt_async_root_free(self.op_ptr, slot.raw()) };
    }
}

/// Yield-then-access polling state machine backing [`crate::api::Access`].
pub(crate) struct AsyncAccessState {
    paused: bool,
}

impl AsyncAccessState {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self { paused: false }
    }

    /// Yields once if the runtime scheduler requests it, then transitions into
    /// `RUNNING` and executes `f` with a [`TableScope<'s>`].
    pub(crate) fn poll_with<'s, F, R>(
        &mut self,
        scope: &mut AsyncScope<'s>,
        cx: &mut Context<'_>,
        f: &mut Option<F>,
        invoke: impl FnOnce(F, &mut TableScope<'s>) -> R,
    ) -> Poll<R> {
        let ctx = polling_worker();
        let worker = WorkerRoots::new(ctx);
        // SAFETY: `ctx` is the active polling worker.
        if !self.paused && unsafe { worker.should_yield() } {
            self.paused = true;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let func = f.take().expect("a finished `baml.access` was polled again");
        // SAFETY: `ctx` came from `polling_worker()` above.
        Poll::Ready(unsafe {
            scope.enter_table_access_on(ctx, |table_scope| invoke(func, table_scope))
        })
    }
}

// ---------------------------------------------------------------------------
// Compile-time auto-trait & layout assertions for `gc_core` primitives
// ---------------------------------------------------------------------------

const _: () = {
    assert!(size_of::<GcRef<'static>>() == size_of::<RawVal>());
    assert!(align_of::<GcRef<'static>>() == align_of::<RawVal>());
};

const _: fn() = || {
    fn assert_send<T: Send>() {}
    fn assert_sync<T: Sync>() {}

    assert_send::<AsyncScope<'_>>();
    assert_sync::<AsyncScope<'_>>();
    assert_send::<AsyncSlot<'_>>();
    assert_sync::<AsyncSlot<'_>>();
    assert_send::<TableSlot<'_>>();
    assert_sync::<TableSlot<'_>>();
};

#[cfg(test)]
mod tests {
    use std::{
        marker::PhantomData,
        mem::{align_of, size_of},
        ptr::{self, NonNull},
    };

    use baml_type::RealizedTy;
    use bex2_abi::OSWorker;
    use bex2_heap::StackMaps;
    use bex2_heap_types::{BytesObject, Object, ThinPtr, TruncatedTypeTag, Value};
    use bex2_runtime as _;

    use super::*;
    use crate::{AsyncCx, AsyncGc, Gc, Ref, Str, Type, api};

    const TEST_OBJ_TAG: TruncatedTypeTag = TruncatedTypeTag::from_raw(5);

    #[test]
    #[allow(clippy::unused_self, clippy::needless_borrow)]
    fn gc_core_and_facade_auto_traits_and_zero_cost_layouts() {
        trait NotSend {
            fn is_send(&self) -> bool {
                false
            }
        }
        trait NotSync {
            fn is_sync(&self) -> bool {
                false
            }
        }
        struct Probe<T: ?Sized>(PhantomData<T>);
        impl<T: ?Sized> NotSend for &Probe<T> {}
        impl<T: ?Sized> NotSync for &Probe<T> {}
        #[allow(dead_code)]
        impl<T: Send + ?Sized> Probe<T> {
            fn is_send(&self) -> bool {
                true
            }
        }
        #[allow(dead_code)]
        impl<T: Sync + ?Sized> Probe<T> {
            fn is_sync(&self) -> bool {
                true
            }
        }

        // Core !Send + !Sync primitives
        assert!(!(&Probe::<GcScope<'_>>(PhantomData)).is_send());
        assert!(!(&Probe::<GcScope<'_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<TableScope<'_>>(PhantomData)).is_send());
        assert!(!(&Probe::<TableScope<'_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<RootSlot<'_>>(PhantomData)).is_send());
        assert!(!(&Probe::<RootSlot<'_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<GcRef<'_>>(PhantomData)).is_send());
        assert!(!(&Probe::<GcRef<'_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<AsyncGcScope<'_, '_>>(PhantomData)).is_send());
        assert!(!(&Probe::<AsyncGcScope<'_, '_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<WorkerRoots>(PhantomData)).is_send());
        assert!(!(&Probe::<WorkerRoots>(PhantomData)).is_sync());
        assert!(!(&Probe::<RootTable>(PhantomData)).is_send());
        assert!(!(&Probe::<RootTable>(PhantomData)).is_sync());

        // Core Send + Sync async/table slot primitives
        assert!((&Probe::<AsyncScope<'_>>(PhantomData)).is_send());
        assert!((&Probe::<AsyncScope<'_>>(PhantomData)).is_sync());
        assert!((&Probe::<AsyncSlot<'_>>(PhantomData)).is_send());
        assert!((&Probe::<AsyncSlot<'_>>(PhantomData)).is_sync());
        assert!((&Probe::<TableSlot<'_>>(PhantomData)).is_send());
        assert!((&Probe::<TableSlot<'_>>(PhantomData)).is_sync());

        // User-facing `api` facade auto-traits
        assert!(!(&Probe::<api::Baml<'_>>(PhantomData)).is_send());
        assert!(!(&Probe::<api::Baml<'_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<api::Ref<'_, Str>>(PhantomData)).is_send());
        assert!(!(&Probe::<api::Ref<'_, Str>>(PhantomData)).is_sync());
        assert!(!(&Probe::<api::RefMut<'_, '_, Str>>(PhantomData)).is_send());
        assert!(!(&Probe::<api::RefMut<'_, '_, Str>>(PhantomData)).is_sync());
        assert!((&Probe::<api::Handle<'_, Str>>(PhantomData)).is_send());
        assert!((&Probe::<api::Handle<'_, Str>>(PhantomData)).is_sync());
        assert!((&Probe::<api::Type<'_>>(PhantomData)).is_send());
        assert!((&Probe::<api::Type<'_>>(PhantomData)).is_sync());
        assert!((&Probe::<api::AsyncBaml<'_>>(PhantomData)).is_send());
        assert!((&Probe::<api::AsyncBaml<'_>>(PhantomData)).is_sync());

        // Zero-cost transparent wrapper layouts
        assert_eq!(size_of::<GcRef<'_>>(), size_of::<RawVal>());
        assert_eq!(align_of::<GcRef<'_>>(), align_of::<RawVal>());
        assert_eq!(size_of::<Ref<'_, Str>>(), size_of::<RawVal>());
        assert_eq!(size_of::<api::Ref<'_, Str>>(), size_of::<RawVal>());
        assert_eq!(size_of::<Gc<'_>>(), size_of::<GcScope<'_>>());
        assert_eq!(size_of::<api::Baml<'_>>(), size_of::<TableScope<'_>>());
        assert_eq!(
            size_of::<AsyncGc<'_, '_>>(),
            size_of::<AsyncGcScope<'_, '_>>()
        );
        assert_eq!(size_of::<AsyncCx<'_>>(), size_of::<AsyncScope<'_>>());
        assert_eq!(size_of::<api::AsyncBaml<'_>>(), size_of::<AsyncScope<'_>>());
    }

    #[test]
    fn gc_scope_lifo_drop_scoped_and_unwind_safety() {
        let mut worker = OSWorker::new_standalone(0, StackMaps::empty(), ptr::null());
        let ctx = ptr::from_mut(&mut *worker).cast::<BamlCtx>();
        let roots = WorkerRoots::new(ctx);
        let base_mark = unsafe { roots.mark() };

        // 1. GcScope::Drop pops all roots pushed in its scope.
        {
            let mut scope = unsafe { GcScope::enter(ctx) };
            let s1 =
                unsafe { roots.alloc_string("long string longer than 29 bytes to live on heap!") };
            let slot1 = scope.push(s1);
            let _slot2 = scope.push(RawVal::int(7));
            assert_eq!(scope.root_count(), 2);

            // Moving minor GC preserves rooted heap string.
            unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };
            assert_eq!(
                unsafe { scope.get(slot1).as_str() },
                "long string longer than 29 bytes to live on heap!"
            );

            // 2. Nested `scoped` reclaims all inner roots except the returned one.
            let kept = scope.scoped(|sub| {
                for i in 0..16 {
                    let s = unsafe {
                        sub.roots()
                            .alloc_string(&format!("ephemeral-item-{i}-padding-padding-padding"))
                    };
                    let _ = sub.push(s);
                }
                assert_eq!(sub.root_count(), 16);
                let result = unsafe {
                    sub.roots()
                        .alloc_string("kept-across-nested-scope-and-moving-gc-1234567890")
                };
                sub.push(result)
            });
            assert_eq!(scope.root_count(), 3);
            unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };
            assert_eq!(
                unsafe { scope.get(kept).as_str() },
                "kept-across-nested-scope-and-moving-gc-1234567890"
            );

            // 3. `try_scoped_unit` reclaims inner roots on Err and on unwind.
            let err: Result<(), &str> = scope.try_scoped_unit(|sub| {
                let _ = sub.push(RawVal::int(1));
                let _ = sub.push(RawVal::int(2));
                assert_eq!(sub.root_count(), 2);
                Err("bail")
            });
            assert_eq!(err, Err("bail"));
            assert_eq!(scope.root_count(), 3);

            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = scope.try_scoped_unit::<()>(|sub| {
                    let _ = sub.push(RawVal::int(99));
                    let _ = sub.push(RawVal::int(100));
                    panic!("inner scope boom");
                });
            }));
            assert!(unwound.is_err());
            assert_eq!(scope.root_count(), 3);
        }
        assert_eq!(unsafe { roots.mark() }, base_mark);

        // 4. RootMarkGuard restores mark on unwind.
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = unsafe { RootMarkGuard::enter(ctx) };
            let _ = unsafe { roots.push(RawVal::int(1)) };
            let _ = unsafe { roots.push(RawVal::int(2)) };
            panic!("guard boom");
        }));
        assert!(unwound.is_err());
        assert_eq!(unsafe { roots.mark() }, base_mark);
    }

    #[test]
    fn table_scope_and_type_ops_survive_minor_gc_and_unwind() {
        let mut worker = OSWorker::new_standalone(0, StackMaps::empty(), ptr::null());
        let ctx = ptr::from_mut(&mut *worker).cast::<BamlCtx>();
        let worker_roots = WorkerRoots::new(ctx);
        let base_mark = unsafe { worker_roots.mark() };

        {
            let _outer_guard = unsafe { RootMarkGuard::enter(ctx) };
            let table = RootTable::worker(ctx);
            let mut scope = unsafe { TableScope::new(table) };

            let kept = scope.scoped(|sub| {
                for i in 0..10 {
                    let _ = unsafe {
                        sub.hold_new(|t| {
                            t.worker_roots().alloc_string(&format!(
                                "temp-table-string-{i}-01234567890123456789"
                            ))
                        })
                    };
                }
                unsafe {
                    sub.hold_new(|t| {
                        t.worker_roots()
                            .alloc_string("survived-table-scope-and-moving-gc-0123456789")
                    })
                }
            });
            // Only the returned handle remains above `base_mark`.
            assert_eq!(unsafe { worker_roots.mark() }, base_mark + 1);

            // Moving minor GC relocates heap strings; `TableScope::get` reads updated pointer.
            unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };
            assert_eq!(
                unsafe { scope.get(kept).as_str() },
                "survived-table-scope-and-moving-gc-0123456789"
            );

            // Unwind inside `TableScope::scoped` restores outer mark cleanly.
            let mark_before = unsafe { worker_roots.mark() };
            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = scope.scoped(|sub| {
                    let _ = unsafe {
                        sub.hold_new(|t| t.worker_roots().alloc_string("dropped-on-unwind"))
                    };
                    panic!("table scoped boom");
                });
            }));
            assert!(unwound.is_err());
            assert_eq!(unsafe { worker_roots.mark() }, mark_before);

            // Verify unified `RootTable` type reflection matches `WorkerRoots` across minor GC.
            let map_ty_val = unsafe {
                let w = &mut *ctx.cast::<OSWorker>();
                let ty_ptr = w.alloc_type(
                    None,
                    RealizedTy::Map {
                        key: Box::new(RealizedTy::String),
                        value: Box::new(RealizedTy::List(Box::new(RealizedTy::Int))),
                    },
                );
                Value::object(TEST_OBJ_TAG, ty_ptr.cast())
            };
            let ty_slot = unsafe { table.push(map_ty_val) };
            unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };

            assert_eq!(unsafe { table.type_kind(ty_slot) }, TypeKind::Map);
            assert_eq!(unsafe { table.type_display(ty_slot) }, "map<string, int[]>");
            let (k_slot, v_slot) = unsafe { table.type_map_kv(ty_slot) }.expect("map kv");
            unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };
            assert_eq!(unsafe { table.type_kind(k_slot) }, TypeKind::String);
            assert_eq!(unsafe { table.type_kind(v_slot) }, TypeKind::Array);
            assert!(unsafe { table.value_is_type(kept.raw(), k_slot) });
            assert!(!unsafe { table.value_is_type(kept.raw(), v_slot) });
            let elem_slot = unsafe { table.type_array_elem(v_slot) }.expect("array elem");
            assert_eq!(unsafe { table.type_kind(elem_slot) }, TypeKind::Int);

            // Confirm `Type` (crate root) and `api::Type` share identical behavior.
            let gc = unsafe { Gc::from_scope(GcScope::enter(ctx)) };
            let std_ty = Type::from_slot(ty_slot as usize);
            assert_eq!(std_ty.kind(&gc), TypeKind::Map);
            assert_eq!(std_ty.display(&gc), "map<string, int[]>");
            drop(gc);
        }
        assert_eq!(unsafe { worker_roots.mark() }, base_mark);
    }

    #[test]
    fn poll_ctx_and_in_access_guards_prevent_reentrant_polling_and_unwind_cleanly() {
        // Outside any active poll, `polling_worker()` must panic.
        assert!(current_poll_ctx().is_null());
        assert!(std::panic::catch_unwind(polling_worker).is_err());

        let mut dummy = 0usize;
        let fake_ctx = ptr::from_mut(&mut dummy).cast::<BamlCtx>();

        {
            let _poll_guard = PollCtxGuard::enter(fake_ctx);
            assert_eq!(current_poll_ctx(), fake_ctx);
            assert_eq!(polling_worker(), fake_ctx);

            // Inside `InAccessGuard`, `polling_worker()` must panic to forbid
            // re-entrant async polling while `RUNNING` with live `GcRef`s.
            {
                let _access_guard = InAccessGuard::enter();
                let res = std::panic::catch_unwind(polling_worker);
                assert!(
                    res.is_err(),
                    "polling_worker() must reject re-entrant calls inside InAccessGuard"
                );
            }
            // After `InAccessGuard` drops, `polling_worker()` works again.
            assert_eq!(polling_worker(), fake_ctx);

            // Even after a panic unwind inside `InAccessGuard`, TLS state is restored.
            let unwound = std::panic::catch_unwind(|| {
                let _access_guard = InAccessGuard::enter();
                panic!("unwind inside access");
            });
            assert!(unwound.is_err());
            assert_eq!(polling_worker(), fake_ctx);
        }

        // After `PollCtxGuard` drops, poll ctx is restored to null.
        assert!(current_poll_ctx().is_null());
    }

    #[test]
    fn async_cx_with_gc_blocks_reentrant_polling_and_restores_roots_before_in_native() {
        let mut worker = OSWorker::new_standalone(0, StackMaps::empty(), ptr::null());
        let ctx = ptr::from_mut(&mut *worker).cast::<BamlCtx>();
        let worker_roots = WorkerRoots::new(ctx);
        let base_mark = unsafe { worker_roots.mark() };

        // Simulate an active async poll (`PollCtxGuard` installed, worker in `IN_NATIVE`).
        let _poll_guard = PollCtxGuard::enter(ctx);
        let native_guard = unsafe { NativeGuard::enter(ctx) };

        let mut cx = AsyncCx::from_scope(unsafe { AsyncScope::new(0) });
        let result = cx.with_gc(|gc| {
            // Re-entrant async polling must be rejected while inside `with_gc` (`RUNNING`).
            assert!(
                std::panic::catch_unwind(polling_worker).is_err(),
                "AsyncCx::with_gc must reject re-entrant polling_worker()"
            );
            let s = gc.alloc_str("local-in-with-gc-012345678901234567890123456789");
            assert_eq!(gc.root_count(), 1);
            Gc::str(gc, &s).to_owned()
        });
        assert_eq!(result, "local-in-with-gc-012345678901234567890123456789");

        // `IN_ACCESS` is cleared after `with_gc` returns.
        assert_eq!(polling_worker(), ctx);

        // Unwinding inside `with_gc` still pops local roots before re-entering `IN_NATIVE`
        // and clears `IN_ACCESS`.
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cx.with_gc(|gc| {
                let _ = gc.alloc_str("leaked-if-not-popped-012345678901234567890123456789");
                panic!("with_gc unwind");
            });
        }));
        assert!(unwound.is_err());
        assert_eq!(polling_worker(), ctx);

        // Re-enter `RUNNING` and confirm all local roots were popped in LIFO order.
        drop(native_guard);
        assert_eq!(unsafe { worker_roots.mark() }, base_mark);
    }

    #[test]
    fn gc_ref_classify_json_handles_primitives_and_rejects_non_json() {
        let null_ref = unsafe { GcRef::from_raw(RawVal::NULL) };
        assert!(matches!(null_ref.classify_json(), Some(JsonKind::Null)));

        let bool_ref = unsafe { GcRef::from_raw(RawVal::boolean(true)) };
        assert!(matches!(
            bool_ref.classify_json(),
            Some(JsonKind::Bool(true))
        ));

        let int_ref = unsafe { GcRef::from_raw(RawVal::int(-42)) };
        assert!(matches!(int_ref.classify_json(), Some(JsonKind::Int(-42))));

        let float_ref = unsafe { GcRef::from_raw(RawVal::float(2.5)) };
        assert!(matches!(
            float_ref.classify_json(),
            Some(JsonKind::Float(v)) if v.to_bits() == 2.5_f64.to_bits()
        ));

        // Bytes is NOT a valid JSON value -> `classify_json` returns `None`.
        let bytes_obj = BytesObject::new(&[1, 2, 3]);
        let bytes_val = unsafe {
            Value::object(
                TEST_OBJ_TAG,
                ThinPtr::<Object>::from_addr(NonNull::new_unchecked(
                    (&raw const bytes_obj).cast_mut().cast(),
                )),
            )
        };
        let bytes_ref = unsafe { GcRef::from_raw(bytes_val) };
        assert!(bytes_ref.classify_json().is_none());
    }
}
