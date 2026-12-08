//! Zero-Rust-frame resumable driver state machines for all runtime operations
//! that may invoke compiled BAML hooks or interface methods (`NB-01`, `NB-02`,
//! `NB-34`, `NB-52`, `NB-56`, `NB-57`).
//!
//! ## Architecture
//! - Every `baml_rt_*_start` runs the lean synchronous Rust fast path first
//!   (`0` heap allocations, `0` `DriverState`, `0` `ArrayObject`).
//! - Only when a BAML hook or custom interface method is actually encountered
//!   does it allocate a `DriverState` wrapped in a GC-traced `RustInstanceObject`
//!   (via `box_payload_vtable`) plus a `roots: ArrayObject`, and return
//!   `HOOK_STEP_CALL` (or `HOOK_STEP_TAIL_CALL` for single-step tail calls
//!   with zero driver allocation).
//! - Inside every resumable driver, leaves and non-hooked subtrees delegate
//!   directly back to the single-source-of-truth `*_depth_fast` helpers in
//!   [`crate::ops`] and [`crate::json`], entering iterative frames only on
//!   `Err(NeedsResumable)`.
//! - **GC Root Invariant:** `DriverState` stores **ZERO raw `Value`s or heap
//!   pointers** — ONLY `usize` indices into `roots: ArrayObject` (plus immutable
//!   non-moving arena `ThinPtr`s).

use std::{
    any::TypeId,
    cmp::Ordering as StdOrdering,
    ffi::c_void,
    fmt::Write as _,
    io::Write as _,
    marker::PhantomData,
    ptr::{self, NonNull},
    sync::atomic::{AtomicU32, Ordering},
};

use baml_type::{RealizedTy, TyTemplate};
use bex2_abi::{
    CLASS_HOOK_EQ, CLASS_HOOK_FROM_JSON, CLASS_HOOK_HASH, CLASS_HOOK_TO_JSON, CLASS_HOOK_TO_STRING,
    HookStepOut, OSWorker, RtPanic, TAG_OBJ_GENERIC, WellKnownClass, array_storage_data_ptr,
    instance_slots_ptr, lookup_class_hook_ptr, map_entries_hashes_ptr_raw, map_entries_records_ptr,
    rust_instance_to_value, tuple_data_ptr, value_as_raw_ptr, value_from_parts, value_layout,
};
use bex2_heap_types::{
    ArrayObject, CellObject, ClassObject, EnumObject, EnumVariantObject, InstanceObject,
    InterfaceObject, MapEntriesObject, MapObject, Object, ObjectLayout, PackageObject,
    RustInstanceData, RustInstanceObject, RustPayloadVTable, ThinPtr, TupleObject, TypeAliasObject,
    TypeHead, TypeObject, Value,
};

use crate::{
    json::{
        DecodeErr, FastDecodeErr, FastSerializeErr, JsonTy, SerializeErr,
        extract_decode_error_instance, json_node_to_dynamic_value, parse_json_map_key,
        parse_serde_json_depth_fast, parse_serde_json_fast, stringify_json_value_fast,
        throw_json_decode_error, throw_json_parse_error, throw_json_serialization_error,
        ty_accepts_null, ty_is_null, unwrap_nullable_jty, value_to_serde_json_depth_fast,
    },
    ops::{
        DispatchBinaryFast, FORMAT_MAX_NODES, FastHashErr, MAX_RECURSION_DEPTH, NeedsResumable,
        array_join_fast, array_push, compare_structural_depth_fast, compare_structural_fast,
        dispatch_binary_op_fast, find_equals_hash_method_idx, finish_default_hasher_via_class,
        fold_hash_u32, format_stack_trace_value, format_value_depth, format_value_fast,
        hash_structural_depth_fast, hash_structural_fast, hash_value_depth_fast, hash_value_fast,
        is_default_hasher, lock_container_rooted, map_collect_locked_candidates,
        map_collect_seqlock_candidates_rooted, map_finish_get_or_insert_locked,
        map_finish_remove_locked, map_finish_set_locked, map_get_fast, map_get_or_insert_fast,
        map_get_or_null_fast, map_has_fast, map_init_empty_locked, map_key_needs_custom_eq,
        map_lookup_seqlock_fast, map_probe_locked, map_rehash_locked, map_remove_fast, map_set,
        map_set_fast, new_default_hasher_via_class, ordering_from_baml_value,
        ordering_to_baml_value, push_framed_hash_bytes, read_inst_slot, read_str,
        resolve_custom_interface_method, resolve_virtual_trampoline,
        snapshot_array_len_and_storage, snapshot_map_backing, splitmix64, unlock_container,
        unwrap_cells, value_eq_depth_fast, value_eq_fast, write_default_hasher_via_class,
    },
};

/// Maximum epoch-mismatch retries after custom `Equals` hooks during a mutating
/// `Map` operation before throwing a bounded panic instead of livelocking (`NB-57`).
pub(crate) const MAX_MAP_HOOK_RETRIES: u32 = 64;

// ============================================================================
// Box<T> RustPayloadVTable, GC-Rooted RootPool, and Shared Helpers
// ============================================================================

struct BoxPayloadVTableStorage<T>(PhantomData<T>);

impl<T: Send + 'static> BoxPayloadVTableStorage<T> {
    unsafe extern "C" fn drop_box(ptr: *mut c_void) {
        if !ptr.is_null() {
            // SAFETY: `ptr` was created via `Box::into_raw`.
            unsafe { drop(Box::from_raw(ptr.cast::<T>())) };
        }
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<T>,
        drop_fn: Self::drop_box,
        clone_fn: None,
    };
}

/// Returns the `'static` [`RustPayloadVTable`] for a `Box<T>` payload stored
/// directly via `Box::into_raw`.
#[inline]
const fn box_payload_vtable<T: Send + 'static>() -> &'static RustPayloadVTable {
    &BoxPayloadVTableStorage::<T>::VTABLE
}

fn alloc_driver_state(w: &mut OSWorker, driver: DriverState) -> Value {
    let cls = w.runtime().anonymous_rust_class();
    let raw = Box::into_raw(Box::new(Some(driver))).cast::<c_void>();
    let payload =
        unsafe { RustInstanceData::new(raw, Some(box_payload_vtable::<Option<DriverState>>())) };
    let ri = unsafe { w.alloc_rust_instance(cls, payload, &[]) };
    unsafe { rust_instance_to_value(ri) }
}

unsafe fn take_driver_slot<'a>(state_val: Value) -> Option<&'a mut Option<DriverState>> {
    if unsafe { value_layout(state_val) } != Some(ObjectLayout::RustInstance) {
        return None;
    }
    let raw = value_as_raw_ptr(state_val);
    let ri =
        unsafe { ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let payload = unsafe { ri.as_ref().payload() };
    let vtable = payload.vtable()?;
    if (vtable.type_id)() != TypeId::of::<Option<DriverState>>() || payload.data().is_null() {
        return None;
    }
    Some(unsafe { &mut *payload.data().cast::<Option<DriverState>>() })
}

/// GC-traced root pool backed by a single `ArrayObject` rooted on `OSWorker::root_stack`
/// for the duration of a single Rust step.
struct RootPool {
    r_arr: usize,
}

impl RootPool {
    fn new(w: &mut OSWorker) -> Self {
        let arr = w.alloc_array_val(8, None);
        Self {
            r_arr: w.push_root(arr),
        }
    }

    fn from_existing(w: &mut OSWorker, roots_val: Value) -> Self {
        Self {
            r_arr: w.push_root(roots_val),
        }
    }

    #[inline]
    fn value(&self, w: &OSWorker) -> Value {
        w.get_root(self.r_arr)
    }

    #[inline]
    fn push(&self, w: &mut OSWorker, val: Value) -> usize {
        let arr = w.get_root(self.r_arr);
        unsafe { array_push(w, arr, val) };
        let cur_arr = value_as_raw_ptr(w.get_root(self.r_arr)).cast::<ArrayObject>();
        let (len, _) = unsafe { snapshot_array_len_and_storage(cur_arr) };
        len - 1
    }

    /// Roots `b` across `push(a)` and returns `(r_a, r_b)`.
    #[inline]
    fn push_pair(&self, w: &mut OSWorker, a: Value, b: Value) -> (usize, usize) {
        let tmark = w.root_mark();
        let t_b = w.push_root(b);
        let r_a = self.push(w, a);
        let r_b = self.push(w, w.get_root(t_b));
        w.pop_roots_to(tmark);
        (r_a, r_b)
    }

    /// Roots a raw `(Value, Value)` list on `w.root_stack` and pushes every pair into `self`.
    fn push_pairs_from_raw(
        &self,
        w: &mut OSWorker,
        raw: Vec<(Value, Value)>,
    ) -> Vec<(usize, usize)> {
        let tmark = w.root_mark();
        let tmp: Vec<(usize, usize)> = raw
            .into_iter()
            .map(|(k, v)| (w.push_root(k), w.push_root(v)))
            .collect();
        let mut out = Vec::with_capacity(tmp.len());
        for (tk, tv) in tmp {
            let rk = self.push(w, w.get_root(tk));
            let rv = self.push(w, w.get_root(tv));
            out.push((rk, rv));
        }
        w.pop_roots_to(tmark);
        out
    }

    /// Snapshots all live `(key, value)` entries of a `MapObject` into `self`.
    fn push_map_entries_snapshot(&self, w: &mut OSWorker, map_val: Value) -> Vec<(usize, usize)> {
        let cur_map = value_as_raw_ptr(map_val).cast::<MapObject>();
        let (entries_ptr, _) = unsafe { snapshot_map_backing(cur_map) };
        let used =
            unsafe { (&*(&raw const (*cur_map).used).cast::<AtomicU32>()).load(Ordering::Acquire) }
                as usize;
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
        let mut raw_pairs = Vec::new();
        if cap > 0 && used > 0 {
            let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
            let limit = used.min(cap);
            let records = unsafe { map_entries_records_ptr(entries_raw) };
            let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };
            for i in 0..limit {
                let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                if h == 0 {
                    continue;
                }
                let rec = unsafe { &*records.add(i) };
                raw_pairs.push((rec.key.get_relaxed(), rec.value.get_relaxed()));
            }
        }
        self.push_pairs_from_raw(w, raw_pairs)
    }

    /// Pushes `active` pool entries onto `w.root_stack` for GC-safe fast-path cycle checks.
    fn push_active_roots(&self, w: &mut OSWorker, active: &[usize]) -> Vec<usize> {
        active
            .iter()
            .map(|&r| {
                let v = self.get(w, r);
                w.push_root(v)
            })
            .collect()
    }

    /// Pushes `active` pool pairs onto `w.root_stack` for `CompareDriver` fast-path cycle checks.
    fn push_active_pair_roots(
        &self,
        w: &mut OSWorker,
        active: &[(usize, usize)],
    ) -> Vec<(usize, usize)> {
        active
            .iter()
            .map(|&(rl, rr)| {
                let vl = self.get(w, rl);
                let vr = self.get(w, rr);
                (w.push_root(vl), w.push_root(vr))
            })
            .collect()
    }

    #[inline]
    fn get(&self, w: &OSWorker, idx: usize) -> Value {
        let cur_arr = value_as_raw_ptr(w.get_root(self.r_arr)).cast::<ArrayObject>();
        let (_, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
        unsafe { (*data.add(idx)).get_relaxed() }
    }
}

/// Pending zero-Rust-frame BAML call described purely via `RootPool` indices so
/// allocating `DriverState` afterwards can safely trigger Cheney GC.
struct HookCall {
    fn_ptr: *const c_void,
    arg_roots: [Option<usize>; 2],
    argc: usize,
    type_args_root: Option<usize>,
    ntypeargs: usize,
}

impl HookCall {
    fn one_arg(fn_ptr: *const c_void, r_arg0: usize) -> Self {
        Self {
            fn_ptr,
            arg_roots: [Some(r_arg0), None],
            argc: 1,
            type_args_root: None,
            ntypeargs: 0,
        }
    }

    fn two_args(fn_ptr: *const c_void, r_arg0: usize, r_arg1: usize) -> Self {
        Self {
            fn_ptr,
            arg_roots: [Some(r_arg0), Some(r_arg1)],
            argc: 2,
            type_args_root: None,
            ntypeargs: 0,
        }
    }
}

enum DriverStep<T> {
    Done(T),
    Call(HookCall),
}

/// Resolves a virtual interface method (and its leading `frame_type_args` if generic)
/// into a [`HookCall`] backed by `pool`.
unsafe fn resolve_virtual_hook_call(
    w: &mut OSWorker,
    pool: &RootPool,
    r_recv: usize,
    iface: Option<ThinPtr<InterfaceObject>>,
    method_idx: u32,
    r_arg1: Option<usize>,
) -> Option<HookCall> {
    let mut frame_ta = [Value::NULL; 16];
    let mut n_frame = 0usize;
    let recv = pool.get(w, r_recv);
    let fn_ptr = unsafe {
        resolve_virtual_trampoline(
            w,
            recv,
            iface,
            ptr::null(),
            0,
            method_idx,
            frame_ta.as_mut_ptr(),
            frame_ta.len(),
            &raw mut n_frame,
        )
    };
    if fn_ptr.is_null() {
        return None;
    }
    let type_args_root = if n_frame > 0 {
        let ta_mark = w.root_mark();
        for &tv in &frame_ta[..n_frame] {
            w.push_root(tv);
        }
        let ta_arr = w.alloc_array_val(n_frame, None);
        let r_ta_local = w.push_root(ta_arr);
        for i in 0..n_frame {
            let tv = w.get_root(ta_mark + i);
            unsafe { array_push(w, w.get_root(r_ta_local), tv) };
        }
        let final_ta = w.get_root(r_ta_local);
        w.pop_roots_to(ta_mark);
        Some(pool.push(w, final_ta))
    } else {
        None
    };
    let (arg_roots, argc) = match r_arg1 {
        Some(r1) => ([Some(r_recv), Some(r1)], 2),
        None => ([Some(r_recv), None], 1),
    };
    Some(HookCall {
        fn_ptr,
        arg_roots,
        argc,
        type_args_root,
        ntypeargs: n_frame,
    })
}

fn is_cancelled_exception(w: &OSWorker, exc: Value) -> bool {
    let Some(cls) = w.runtime().well_known_class(WellKnownClass::Cancelled) else {
        return false;
    };
    if unsafe { value_layout(exc) } != Some(ObjectLayout::Instance) {
        return false;
    }
    let Some(obj) = exc.as_ptr() else {
        return false;
    };
    let inst = unsafe { obj.cast::<InstanceObject>().as_ref() };
    *inst.class() == cls
}

/// Shared resumable exception/value formatter that re-propagates `Cancelled`,
/// tries `format_value_fast` synchronously, and falls back to [`FormatDriver`] with
/// a `fallback` message if formatting itself throws.
enum HookFormatStart {
    Ready(String),
    NeedCall(HookCall, HookExceptionFormatter),
    Cancelled,
}

enum HookFormatResume {
    Ready(String),
    NeedCall(HookCall),
    Cancelled,
}

struct HookExceptionFormatter {
    sub: FormatDriver,
    fallback: &'static str,
}

impl HookExceptionFormatter {
    /// Starts formatting a caught exception `(exc, ctx)` (re-raising if `Cancelled`).
    fn start_caught(
        w: &mut OSWorker,
        pool: &RootPool,
        exc: Value,
        ctx: Value,
        fallback: &'static str,
    ) -> HookFormatStart {
        if is_cancelled_exception(w, exc) {
            w.rethrow_exception(exc, ctx);
            return HookFormatStart::Cancelled;
        }
        let r_exc = pool.push(w, exc);
        Self::start_rooted(w, pool, r_exc, fallback)
    }

    /// Starts formatting an already-rooted value (used by `MapOpDriver::FormatMissingKey`).
    fn start_rooted(
        w: &mut OSWorker,
        pool: &RootPool,
        r_val: usize,
        fallback: &'static str,
    ) -> HookFormatStart {
        match unsafe { format_value_fast(w, pool.get(w, r_val), false) } {
            Ok(msg) => HookFormatStart::Ready(msg),
            Err(NeedsResumable) => {
                let mut sub = FormatDriver::new(r_val, false);
                match sub.step(w, pool, None) {
                    DriverStep::Call(c) => HookFormatStart::NeedCall(c, Self { sub, fallback }),
                    DriverStep::Done(msg) => HookFormatStart::Ready(msg),
                }
            }
        }
    }

    fn resume(&mut self, w: &mut OSWorker, pool: &RootPool, hook_ret: Value) -> HookFormatResume {
        if let Some((exc, ctx)) = w.take_exception() {
            if is_cancelled_exception(w, exc) {
                w.rethrow_exception(exc, ctx);
                return HookFormatResume::Cancelled;
            }
            return HookFormatResume::Ready(self.fallback.to_string());
        }
        match self.sub.step(w, pool, Some(hook_ret)) {
            DriverStep::Call(c) => HookFormatResume::NeedCall(c),
            DriverStep::Done(msg) => HookFormatResume::Ready(msg),
        }
    }
}

// ============================================================================
// Sub-Machine 1: HashDriver (Map Key Hashing with Custom `baml.Hash` Hooks)
// ============================================================================

enum HashFrame {
    Tuple {
        r_tup: usize,
        idx: usize,
        len: usize,
        acc: u64,
    },
    InstanceFields {
        r_inst: usize,
        type_args: usize,
        field_count: usize,
        idx: usize,
        acc: u64,
    },
    AfterCustomHook {
        r_hasher: usize,
    },
    Cell,
    Array {
        r_arr: usize,
        idx: usize,
        len: usize,
        acc: u64,
    },
    Map {
        entries: Vec<(usize, usize)>,
        idx: usize,
        doing_val: bool,
        cur_kh: u64,
        sum_acc: u64,
        xor_acc: u64,
    },
}

struct HashDriver {
    frames: Vec<HashFrame>,
    active: Vec<usize>,
    pending_r_val: Option<usize>,
    pending_res: Option<Result<u32, String>>,
}

impl HashDriver {
    fn new(r_val: usize) -> Self {
        Self {
            frames: Vec::new(),
            active: Vec::new(),
            pending_r_val: Some(r_val),
            pending_res: None,
        }
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<Result<u32, String>> {
        if hook_ret.is_some() {
            // Resumed after custom `$hook.hash(inst, default_hasher)`.
            let Some(HashFrame::AfterCustomHook { r_hasher }) = self.frames.pop() else {
                return DriverStep::Done(Ok(1));
            };
            let finish_val = unsafe { finish_default_hasher_via_class(w, pool.get(w, r_hasher)) };
            self.active.pop();
            if w.has_exception() {
                return DriverStep::Done(Ok(1));
            }
            let h = finish_val.as_int().unwrap_or(0).cast_unsigned();
            self.pending_res = Some(Ok(fold_hash_u32(splitmix64(h))));
        }

        loop {
            if let Some(res) = self.pending_res.take() {
                let h_u32 = match res {
                    Ok(h) => h,
                    Err(e) => return DriverStep::Done(Err(e)),
                };
                let Some(top) = self.frames.last_mut() else {
                    return DriverStep::Done(Ok(h_u32));
                };
                match top {
                    HashFrame::Tuple { acc, .. }
                    | HashFrame::InstanceFields { acc, .. }
                    | HashFrame::Array { acc, .. } => {
                        *acc = splitmix64(acc.rotate_left(13) ^ u64::from(h_u32));
                    }
                    HashFrame::Cell => {
                        self.frames.pop();
                        self.active.pop();
                        self.pending_res = Some(Ok(h_u32));
                        continue;
                    }
                    HashFrame::Map {
                        doing_val,
                        cur_kh,
                        sum_acc,
                        xor_acc,
                        ..
                    } => {
                        if !*doing_val {
                            *cur_kh = u64::from(h_u32);
                            *doing_val = true;
                        } else {
                            let vh = u64::from(h_u32);
                            let mix = splitmix64(
                                cur_kh.rotate_left(19) ^ splitmix64(vh ^ 0x9e37_79b9_7f4a_7c15),
                            );
                            *sum_acc = sum_acc.wrapping_add(mix);
                            *xor_acc ^= mix;
                            *doing_val = false;
                        }
                    }
                    HashFrame::AfterCustomHook { .. } => unreachable!(),
                }
            }

            if let Some(r_val) = self.pending_r_val.take() {
                // Delegate leaves and non-hooked subtrees to single-source-of-truth `hash_value_depth_fast`.
                let tmark = w.root_mark();
                let mut active_roots = pool.push_active_roots(w, &self.active);
                let val = pool.get(w, r_val);
                let fast =
                    unsafe { hash_value_depth_fast(w, val, &mut active_roots, self.frames.len()) };
                w.pop_roots_to(tmark);
                match fast {
                    Ok(h) => {
                        self.pending_res = Some(Ok(h));
                        continue;
                    }
                    Err(FastHashErr::Unhashable(e)) => return DriverStep::Done(Err(e)),
                    Err(FastHashErr::NeedsResumable) => {}
                }

                // Only container/hook layouts can return `NeedsResumable`.
                let val = pool.get(w, r_val);
                match unsafe { value_layout(val) } {
                    Some(ObjectLayout::Cell) => {
                        self.active.push(r_val);
                        let inner = unsafe {
                            (*value_as_raw_ptr(val).cast::<CellObject>())
                                .value
                                .get_relaxed()
                        };
                        let r_inner = pool.push(w, inner);
                        self.frames.push(HashFrame::Cell);
                        self.pending_r_val = Some(r_inner);
                    }
                    Some(ObjectLayout::Tuple) => {
                        let raw = value_as_raw_ptr(val);
                        let tup = unsafe {
                            ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                        };
                        let len = unsafe { *tup.as_ref().len() } as usize;
                        self.active.push(r_val);
                        self.frames.push(HashFrame::Tuple {
                            r_tup: r_val,
                            idx: 0,
                            len,
                            acc: 0x243f_6a88_85a3_08d3u64 ^ (len as u64),
                        });
                    }
                    Some(ObjectLayout::Instance) => {
                        let raw = value_as_raw_ptr(val);
                        let inst = unsafe {
                            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                        };
                        let cls_ref = unsafe { inst.as_ref().class().as_ref() };
                        self.active.push(r_val);
                        if let Some(hash_fn) =
                            unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_HASH) }
                        {
                            let hasher = unsafe { new_default_hasher_via_class(w) };
                            if w.has_exception() || hasher.is_null() {
                                self.active.pop();
                                return DriverStep::Done(Ok(1));
                            }
                            let r_hasher = pool.push(w, hasher);
                            self.frames.push(HashFrame::AfterCustomHook { r_hasher });
                            return DriverStep::Call(HookCall::two_args(
                                hash_fn.cast::<c_void>(),
                                r_val,
                                r_hasher,
                            ));
                        }
                        let type_tag = cls_ref.type_tag().raw();
                        let type_args = usize::from(*cls_ref.type_args());
                        let field_count = usize::from(*cls_ref.field_count());
                        self.frames.push(HashFrame::InstanceFields {
                            r_inst: r_val,
                            type_args,
                            field_count,
                            idx: 0,
                            acc: 0x3b9a_ca00_1f83_d9abu64 ^ type_tag,
                        });
                    }
                    Some(ObjectLayout::RustInstance) => {
                        let raw = value_as_raw_ptr(val);
                        let ri = unsafe {
                            ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                                raw.cast(),
                            ))
                        };
                        let cls_ref = unsafe { ri.as_ref().class().as_ref() };
                        if let Some(hash_fn) =
                            unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_HASH) }
                        {
                            let hasher = unsafe { new_default_hasher_via_class(w) };
                            if w.has_exception() || hasher.is_null() {
                                return SubStep::Done(Ok(1));
                            }
                            let r_hasher = pool.push(w, hasher);
                            self.active.push(r_val);
                            self.frames.push(HashFrame::AfterCustomHook { r_hasher });
                            return SubStep::Call(HookCall::two_args(
                                hash_fn.cast::<c_void>(),
                                r_val,
                                r_hasher,
                            ));
                        }
                        unreachable!("hash_value_depth_fast handles non-hooked RustInstance");
                    }
                    Some(ObjectLayout::Array) => {
                        let cur_arr = value_as_raw_ptr(val).cast::<ArrayObject>();
                        let (len, _) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                        self.active.push(r_val);
                        self.frames.push(HashFrame::Array {
                            r_arr: r_val,
                            idx: 0,
                            len,
                            acc: 0x6a09_e667_f3bc_c908u64 ^ (len as u64),
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        self.active.push(r_val);
                        let entries = pool.push_map_entries_snapshot(w, val);
                        self.frames.push(HashFrame::Map {
                            entries,
                            idx: 0,
                            doing_val: false,
                            cur_kh: 0,
                            sum_acc: 0,
                            xor_acc: 0,
                        });
                    }
                    _ => unreachable!("hash_value_depth_fast handles all non-container layouts"),
                }
                continue;
            }

            // Advance the top frame.
            let Some(top) = self.frames.last_mut() else {
                return DriverStep::Done(Ok(1));
            };
            match top {
                HashFrame::Tuple {
                    r_tup,
                    idx,
                    len,
                    acc,
                } => {
                    if *idx >= *len {
                        let out = fold_hash_u32(*acc);
                        self.frames.pop();
                        self.active.pop();
                        self.pending_res = Some(Ok(out));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_tup));
                        let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                        self.pending_r_val = Some(pool.push(w, elem));
                    }
                }
                HashFrame::InstanceFields {
                    r_inst,
                    type_args,
                    field_count,
                    idx,
                    acc,
                } => {
                    if *idx >= *field_count {
                        let out = fold_hash_u32(*acc);
                        self.frames.pop();
                        self.active.pop();
                        self.pending_res = Some(Ok(out));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                        let fv = unsafe {
                            (*instance_slots_ptr(cur_raw).add(*type_args + i)).get_relaxed()
                        };
                        self.pending_r_val = Some(pool.push(w, fv));
                    }
                }
                HashFrame::Array {
                    r_arr,
                    idx,
                    len,
                    acc,
                } => {
                    let cur_arr = value_as_raw_ptr(pool.get(w, *r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if *idx >= *len || *idx >= cur_len {
                        let out = fold_hash_u32(*acc);
                        self.frames.pop();
                        self.active.pop();
                        self.pending_res = Some(Ok(out));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let data =
                            unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                        let elem = unsafe { (*data.add(i)).get_relaxed() };
                        self.pending_r_val = Some(pool.push(w, elem));
                    }
                }
                HashFrame::Map {
                    entries,
                    idx,
                    doing_val,
                    sum_acc,
                    xor_acc,
                    ..
                } => {
                    if *idx >= entries.len() {
                        let count = entries.len() as u64;
                        let out = fold_hash_u32(splitmix64(
                            0xbb67_ae85_84ca_a73bu64 ^ count ^ *sum_acc ^ xor_acc.rotate_left(7),
                        ));
                        self.frames.pop();
                        self.active.pop();
                        self.pending_res = Some(Ok(out));
                    } else if !*doing_val {
                        self.pending_r_val = Some(entries[*idx].0);
                    } else {
                        let r_v = entries[*idx].1;
                        *idx += 1;
                        self.pending_r_val = Some(r_v);
                    }
                }
                HashFrame::AfterCustomHook { .. } | HashFrame::Cell => unreachable!(),
            }
        }
    }
}

// ============================================================================
// Sub-Machine 2: FormatDriver (`ToString` + `NB-56` Cycle & 256-Node Cap)
// ============================================================================

enum FormatFrame {
    Array {
        r_arr: usize,
        idx: usize,
        len: usize,
    },
    Tuple {
        r_tup: usize,
        idx: usize,
        len: usize,
    },
    Map {
        entries: Vec<(usize, usize)>,
        idx: usize,
        doing_val: bool,
    },
    Instance {
        r_inst: usize,
        class: ThinPtr<ClassObject>,
        idx: usize,
    },
    Cell,
    AfterToStringHook,
}

struct FormatDriver {
    buf: String,
    frames: Vec<FormatFrame>,
    active: Vec<usize>,
    nodes_remaining: usize,
    pending: Option<(usize, bool)>,
}

impl FormatDriver {
    fn new(r_val: usize, skip_top_hook: bool) -> Self {
        Self {
            buf: String::new(),
            frames: Vec::new(),
            active: Vec::new(),
            nodes_remaining: FORMAT_MAX_NODES,
            pending: Some((r_val, skip_top_hook)),
        }
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<String> {
        if let Some(ret) = hook_ret
            && matches!(self.frames.last(), Some(FormatFrame::AfterToStringHook))
        {
            self.frames.pop();
            self.active.pop();
            self.buf.push_str(unsafe { read_str(ret).unwrap_or("") });
        }

        loop {
            if let Some((r_val, skip_hook)) = self.pending.take() {
                // Delegate leaves, cycles, budget caps, and non-hooked subtrees to `format_value_depth`.
                let tmark = w.root_mark();
                let mut active_roots = pool.push_active_roots(w, &self.active);
                let mut rem = self.nodes_remaining;
                let val = pool.get(w, r_val);
                let fast = unsafe {
                    format_value_depth(
                        w,
                        val,
                        self.frames.len(),
                        skip_hook,
                        &mut active_roots,
                        &mut rem,
                    )
                };
                w.pop_roots_to(tmark);
                if let Ok(s) = fast {
                    self.nodes_remaining = rem;
                    self.buf.push_str(&s);
                    continue;
                }

                // `format_value_depth` only returns `NeedsResumable` for non-cyclic containers/hooks
                // within `MAX_RECURSION_DEPTH` and with `nodes_remaining > 0`.
                self.nodes_remaining = self.nodes_remaining.saturating_sub(1);
                let val = pool.get(w, r_val);
                match unsafe { value_layout(val) } {
                    Some(ObjectLayout::Cell) => {
                        self.active.push(r_val);
                        let inner = unsafe {
                            (*value_as_raw_ptr(val).cast::<CellObject>())
                                .value
                                .get_relaxed()
                        };
                        self.frames.push(FormatFrame::Cell);
                        self.pending = Some((pool.push(w, inner), false));
                    }
                    Some(ObjectLayout::Array) => {
                        self.active.push(r_val);
                        let cur_arr = value_as_raw_ptr(val).cast::<ArrayObject>();
                        let (len, _) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                        self.buf.push('[');
                        self.frames.push(FormatFrame::Array {
                            r_arr: r_val,
                            idx: 0,
                            len,
                        });
                    }
                    Some(ObjectLayout::Tuple) => {
                        self.active.push(r_val);
                        let tup = unsafe {
                            ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(val).cast(),
                            ))
                        };
                        let len = unsafe { *tup.as_ref().len() } as usize;
                        self.buf.push('(');
                        self.frames.push(FormatFrame::Tuple {
                            r_tup: r_val,
                            idx: 0,
                            len,
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        self.active.push(r_val);
                        let entries = pool.push_map_entries_snapshot(w, val);
                        self.buf.push('{');
                        self.frames.push(FormatFrame::Map {
                            entries,
                            idx: 0,
                            doing_val: false,
                        });
                    }
                    Some(ObjectLayout::Instance) => {
                        let inst = unsafe {
                            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(val).cast(),
                            ))
                        };
                        let class = unsafe { *inst.as_ref().class() };
                        let cls_ref = unsafe { class.as_ref() };
                        self.active.push(r_val);
                        if !skip_hook
                            && let Some(to_str_fn) =
                                unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_TO_STRING) }
                        {
                            self.frames.push(FormatFrame::AfterToStringHook);
                            return DriverStep::Call(HookCall::one_arg(
                                to_str_fn.cast::<c_void>(),
                                r_val,
                            ));
                        }
                        self.buf.push_str(cls_ref.name());
                        self.buf.push_str(" { ");
                        self.frames.push(FormatFrame::Instance {
                            r_inst: r_val,
                            class,
                            idx: 0,
                        });
                    }
                    _ => unreachable!("format_value_depth handles all non-container layouts"),
                }
                continue;
            }

            let Some(top) = self.frames.last_mut() else {
                return DriverStep::Done(std::mem::take(&mut self.buf));
            };
            match top {
                FormatFrame::Cell => {
                    self.frames.pop();
                    self.active.pop();
                }
                FormatFrame::Array { r_arr, idx, len } => {
                    let cur_arr = value_as_raw_ptr(pool.get(w, *r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if *idx >= *len || *idx >= cur_len {
                        self.buf.push(']');
                        self.frames.pop();
                        self.active.pop();
                    } else {
                        let i = *idx;
                        *idx += 1;
                        if i > 0 {
                            self.buf.push_str(", ");
                        }
                        let data =
                            unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                        let elem = unsafe { (*data.add(i)).get_relaxed() };
                        self.pending = Some((pool.push(w, elem), false));
                    }
                }
                FormatFrame::Tuple { r_tup, idx, len } => {
                    if *idx >= *len {
                        self.buf.push(')');
                        self.frames.pop();
                        self.active.pop();
                    } else {
                        let i = *idx;
                        *idx += 1;
                        if i > 0 {
                            self.buf.push_str(", ");
                        }
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_tup));
                        let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                        self.pending = Some((pool.push(w, elem), false));
                    }
                }
                FormatFrame::Map {
                    entries,
                    idx,
                    doing_val,
                } => {
                    if *idx >= entries.len() {
                        self.buf.push('}');
                        self.frames.pop();
                        self.active.pop();
                    } else if !*doing_val {
                        if *idx > 0 {
                            self.buf.push_str(", ");
                        }
                        *doing_val = true;
                        self.pending = Some((entries[*idx].0, false));
                    } else {
                        self.buf.push_str(": ");
                        let r_v = entries[*idx].1;
                        *idx += 1;
                        *doing_val = false;
                        self.pending = Some((r_v, false));
                    }
                }
                FormatFrame::Instance { r_inst, class, idx } => {
                    let cls_ref = unsafe { class.as_ref() };
                    let fields = cls_ref.fields();
                    if *idx >= fields.len() {
                        self.buf.push_str(" }");
                        self.frames.pop();
                        self.active.pop();
                    } else {
                        let i = *idx;
                        *idx += 1;
                        if i > 0 {
                            self.buf.push_str(", ");
                        }
                        let fname: &str = &fields[i].name;
                        self.buf.push_str(fname);
                        self.buf.push_str(": ");
                        let type_args = usize::from(*cls_ref.type_args());
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                        let fv = unsafe {
                            (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed()
                        };
                        self.pending = Some((pool.push(w, fv), false));
                    }
                }
                FormatFrame::AfterToStringHook => unreachable!(),
            }
        }
    }
}

// ============================================================================
// Driver: FormatOpDriver (ToString / ToStringDefault / Eprintln / ArrayJoin / ErrorContext)
// ============================================================================

enum FormatDriverMode {
    ReturnString,
    Eprintln,
    ArrayJoin {
        r_arr: usize,
        sep: String,
        idx: usize,
        acc: String,
    },
    ErrorContext {
        links: Vec<(usize, String)>,
        first: bool,
        acc: String,
    },
}

struct FormatOpDriver {
    sub: Option<FormatDriver>,
    mode: FormatDriverMode,
}

impl FormatOpDriver {
    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        mut hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        const CHAIN_SEP: &str =
            "\n\nDuring handling of the above error, another error occurred:\n\n";
        loop {
            if let Some(sub) = self.sub.as_mut() {
                match sub.step(w, pool, hook_ret.take()) {
                    DriverStep::Call(c) => return DriverStep::Call(c),
                    DriverStep::Done(rendered) => {
                        self.sub = None;
                        match &mut self.mode {
                            FormatDriverMode::ReturnString => {
                                return DriverStep::Done(w.alloc_string_val(&rendered));
                            }
                            FormatDriverMode::Eprintln => {
                                w.in_native(|| {
                                    let mut err = std::io::stderr().lock();
                                    let _ = err.write_all(rendered.as_bytes());
                                    let _ = err.write_all(b"\n");
                                });
                                return DriverStep::Done(Value::NULL);
                            }
                            FormatDriverMode::ArrayJoin { acc, .. } => {
                                acc.push_str(&rendered);
                            }
                            FormatDriverMode::ErrorContext { acc, .. } => {
                                acc.push('\n');
                                acc.push_str(&rendered);
                            }
                        }
                    }
                }
            }

            match &mut self.mode {
                FormatDriverMode::ReturnString | FormatDriverMode::Eprintln => {
                    return DriverStep::Done(Value::NULL);
                }
                FormatDriverMode::ArrayJoin {
                    r_arr,
                    sep,
                    idx,
                    acc,
                } => {
                    let cur_arr = value_as_raw_ptr(pool.get(w, *r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if *idx >= cur_len {
                        let s = std::mem::take(acc);
                        return DriverStep::Done(w.alloc_string_val(&s));
                    }
                    let i = *idx;
                    *idx += 1;
                    if i > 0 {
                        acc.push_str(sep);
                    }
                    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                    let elem = unsafe { (*data.add(i)).get_relaxed() };
                    self.sub = Some(FormatDriver::new(pool.push(w, elem), false));
                }
                FormatDriverMode::ErrorContext { links, first, acc } => {
                    let Some((r_err, trace_str)) = links.pop() else {
                        let s = std::mem::take(acc);
                        return DriverStep::Done(w.alloc_string_val(s.trim_end()));
                    };
                    if !*first {
                        acc.push_str(CHAIN_SEP);
                    }
                    *first = false;
                    acc.push_str(&trace_str);
                    let err_val = pool.get(w, r_err);
                    if let Some(s) = unsafe { read_str(err_val) } {
                        acc.push('\n');
                        acc.push_str(s);
                    } else {
                        self.sub = Some(FormatDriver::new(r_err, true));
                    }
                }
            }
        }
    }
}

// ============================================================================
// Sub-Machine 3: EqDriver (Structural Equality with Custom `Equals` & `Hash` Hooks)
// ============================================================================

enum MapEntryStage {
    NextEntry,
    HashingKey(Box<HashDriver>),
    ProbingCandidates {
        candidates: Vec<(usize, usize)>,
        cand_idx: usize,
    },
    ComparingValue,
}

enum EqFrame {
    Instance {
        r_l: usize,
        r_r: usize,
        type_args: usize,
        field_count: usize,
        idx: usize,
    },
    Array {
        r_l: usize,
        r_r: usize,
        idx: usize,
    },
    Tuple {
        r_l: usize,
        r_r: usize,
        idx: usize,
        len: usize,
    },
    Map {
        r_entries: usize,
        r_other: usize,
        idx: usize,
        limit: usize,
        cur_rk: usize,
        cur_rv: usize,
        stage: MapEntryStage,
    },
    /// Isolates candidate key comparison so `false` advances to the next candidate
    /// instead of failing the outer `EqDriver`.
    CandidateBarrier,
    AfterEqHook,
}

struct EqDriver {
    frames: Vec<EqFrame>,
    pending_pair: Option<(usize, usize)>,
    pending_res: Option<bool>,
}

impl EqDriver {
    fn new(r_l: usize, r_r: usize) -> Self {
        Self {
            frames: Vec::new(),
            pending_pair: Some((r_l, r_r)),
            pending_res: None,
        }
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        mut hook_ret: Option<Value>,
    ) -> DriverStep<bool> {
        if let Some(ret) = hook_ret.take() {
            match self.frames.last_mut() {
                Some(EqFrame::AfterEqHook) => {
                    self.frames.pop();
                    self.pending_res = Some(ret.as_boolean().unwrap_or(false));
                }
                Some(EqFrame::Map {
                    stage: MapEntryStage::HashingKey(hsub),
                    ..
                }) => match hsub.step(w, pool, Some(ret)) {
                    DriverStep::Call(c) => return DriverStep::Call(c),
                    DriverStep::Done(res) => {
                        if w.has_exception() {
                            return DriverStep::Done(false);
                        }
                        self.handle_map_key_hash_done(w, pool, res.ok());
                    }
                },
                _ => return DriverStep::Done(false),
            }
        }

        loop {
            if let Some(eq) = self.pending_res.take() {
                if !eq {
                    let mut hit_barrier = false;
                    while let Some(f) = self.frames.pop() {
                        if matches!(f, EqFrame::CandidateBarrier) {
                            hit_barrier = true;
                            break;
                        }
                    }
                    if !hit_barrier {
                        return DriverStep::Done(false);
                    }
                    continue;
                }
                if matches!(self.frames.last(), Some(EqFrame::CandidateBarrier)) {
                    self.frames.pop();
                    if let Some(EqFrame::Map { cur_rv, stage, .. }) = self.frames.last_mut() {
                        let found_rv = match stage {
                            MapEntryStage::ProbingCandidates {
                                candidates,
                                cand_idx,
                            } => candidates[*cand_idx - 1].1,
                            _ => unreachable!(),
                        };
                        let cur_rv_val = *cur_rv;
                        *stage = MapEntryStage::ComparingValue;
                        self.pending_pair = Some((cur_rv_val, found_rv));
                    }
                    continue;
                }
                if let Some(EqFrame::Map { stage, .. }) = self.frames.last_mut()
                    && matches!(stage, MapEntryStage::ComparingValue)
                {
                    *stage = MapEntryStage::NextEntry;
                }
                if self.frames.is_empty() {
                    return DriverStep::Done(true);
                }
            }

            if let Some((r_l, r_r)) = self.pending_pair.take() {
                let vl = pool.get(w, r_l);
                let vr = pool.get(w, r_r);
                // Delegate all leaves and non-hooked subtrees to `value_eq_depth_fast`.
                if let Ok(eq) = unsafe { value_eq_depth_fast(w, vl, vr, self.frames.len()) } {
                    if w.has_exception() {
                        return DriverStep::Done(false);
                    }
                    self.pending_res = Some(eq);
                    continue;
                }

                // Reload after `value_eq_depth_fast` in case a moving GC safepoint ran.
                let vl = pool.get(w, r_l);
                let vr = pool.get(w, r_r);
                // Only Cell / Instance / Array / Tuple / Map can return `NeedsResumable`.
                let ll = unsafe { value_layout(vl) };
                let rl = unsafe { value_layout(vr) };
                if ll == Some(ObjectLayout::Cell) || rl == Some(ObjectLayout::Cell) {
                    let nl = if ll == Some(ObjectLayout::Cell) {
                        unsafe {
                            (*value_as_raw_ptr(vl).cast::<CellObject>())
                                .value
                                .get_relaxed()
                        }
                    } else {
                        vl
                    };
                    let nr = if rl == Some(ObjectLayout::Cell) {
                        unsafe {
                            (*value_as_raw_ptr(vr).cast::<CellObject>())
                                .value
                                .get_relaxed()
                        }
                    } else {
                        vr
                    };
                    self.pending_pair = Some(pool.push_pair(w, nl, nr));
                    continue;
                }

                match ll {
                    Some(ObjectLayout::Instance) => {
                        let ia = unsafe {
                            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(vl).cast(),
                            ))
                        };
                        let cls_a = unsafe { *ia.as_ref().class() };
                        let cls_ref = unsafe { cls_a.as_ref() };
                        if let Some(eq_fn) =
                            unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_EQ) }
                        {
                            self.frames.push(EqFrame::AfterEqHook);
                            return DriverStep::Call(HookCall::two_args(
                                eq_fn.cast::<c_void>(),
                                r_l,
                                r_r,
                            ));
                        }
                        self.frames.push(EqFrame::Instance {
                            r_l,
                            r_r,
                            type_args: usize::from(*cls_ref.type_args()),
                            field_count: usize::from(*cls_ref.field_count()),
                            idx: 0,
                        });
                    }
                    Some(ObjectLayout::RustInstance) => {
                        let ia = unsafe {
                            ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(vl).cast(),
                            ))
                        };
                        let cls_a = unsafe { *ia.as_ref().class() };
                        let cls_ref = unsafe { cls_a.as_ref() };
                        if let Some(eq_fn) =
                            unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_EQ) }
                        {
                            self.frames.push(EqFrame::AfterEqHook);
                            return SubStep::Call(HookCall::two_args(
                                eq_fn.cast::<c_void>(),
                                r_l,
                                r_r,
                            ));
                        }
                        unreachable!("value_eq_depth_fast handles non-hooked RustInstance");
                    }
                    Some(ObjectLayout::Array) => {
                        self.frames.push(EqFrame::Array { r_l, r_r, idx: 0 });
                    }
                    Some(ObjectLayout::Tuple) => {
                        let ta = unsafe {
                            ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(vl).cast(),
                            ))
                        };
                        let len = unsafe { *ta.as_ref().len() } as usize;
                        self.frames.push(EqFrame::Tuple {
                            r_l,
                            r_r,
                            idx: 0,
                            len,
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        let ma = value_as_raw_ptr(vl).cast::<MapObject>();
                        let (entries_ptr, _) = unsafe { snapshot_map_backing(ma) };
                        let used = unsafe {
                            (&*(&raw const (*ma).used).cast::<AtomicU32>()).load(Ordering::Acquire)
                        } as usize;
                        #[allow(clippy::cast_possible_truncation)]
                        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
                        let limit = if cap > 0 && used > 0 {
                            used.min(cap)
                        } else {
                            0
                        };
                        let r_entries = pool.push(w, unsafe {
                            Value::object(TAG_OBJ_GENERIC, entries_ptr.cast::<Object>())
                        });
                        self.frames.push(EqFrame::Map {
                            r_entries,
                            r_other: r_r,
                            idx: 0,
                            limit,
                            cur_rk: 0,
                            cur_rv: 0,
                            stage: MapEntryStage::NextEntry,
                        });
                    }
                    _ => unreachable!("value_eq_depth_fast handles all non-container layouts"),
                }
                continue;
            }

            let Some(top) = self.frames.last_mut() else {
                return DriverStep::Done(true);
            };
            match top {
                EqFrame::Instance {
                    r_l,
                    r_r,
                    type_args,
                    field_count,
                    idx,
                } => {
                    if *idx >= *field_count {
                        self.frames.pop();
                        self.pending_res = Some(true);
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_l = value_as_raw_ptr(pool.get(w, *r_l));
                        let cur_r = value_as_raw_ptr(pool.get(w, *r_r));
                        let vl = unsafe {
                            (*instance_slots_ptr(cur_l).add(*type_args + i)).get_relaxed()
                        };
                        let vr = unsafe {
                            (*instance_slots_ptr(cur_r).add(*type_args + i)).get_relaxed()
                        };
                        self.pending_pair = Some(pool.push_pair(w, vl, vr));
                    }
                }
                EqFrame::Array { r_l, r_r, idx } => {
                    let cur_l = value_as_raw_ptr(pool.get(w, *r_l)).cast::<ArrayObject>();
                    let cur_r = value_as_raw_ptr(pool.get(w, *r_r)).cast::<ArrayObject>();
                    let (len_l, stl) = unsafe { snapshot_array_len_and_storage(cur_l) };
                    let (len_r, str_) = unsafe { snapshot_array_len_and_storage(cur_r) };
                    if len_l != len_r {
                        self.pending_res = Some(false);
                    } else if *idx >= len_l {
                        self.frames.pop();
                        self.pending_res = Some(true);
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let dl =
                            unsafe { array_storage_data_ptr(stl.addr().as_ptr().cast::<u8>()) };
                        let dr =
                            unsafe { array_storage_data_ptr(str_.addr().as_ptr().cast::<u8>()) };
                        let vl = unsafe { (*dl.add(i)).get_relaxed() };
                        let vr = unsafe { (*dr.add(i)).get_relaxed() };
                        self.pending_pair = Some(pool.push_pair(w, vl, vr));
                    }
                }
                EqFrame::Tuple { r_l, r_r, idx, len } => {
                    if *idx >= *len {
                        self.frames.pop();
                        self.pending_res = Some(true);
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_l = value_as_raw_ptr(pool.get(w, *r_l));
                        let cur_r = value_as_raw_ptr(pool.get(w, *r_r));
                        let vl = unsafe { (*tuple_data_ptr(cur_l).add(i)).value };
                        let vr = unsafe { (*tuple_data_ptr(cur_r).add(i)).value };
                        self.pending_pair = Some(pool.push_pair(w, vl, vr));
                    }
                }
                EqFrame::Map { .. } => {
                    if let Some(call) = self.step_map_frame(w, pool) {
                        return DriverStep::Call(call);
                    }
                }
                EqFrame::CandidateBarrier | EqFrame::AfterEqHook => unreachable!(),
            }
        }
    }

    fn handle_map_key_hash_done(&mut self, w: &mut OSWorker, pool: &RootPool, res: Option<u32>) {
        let Some(hash) = res else {
            self.pending_res = Some(false);
            return;
        };
        let Some(EqFrame::Map {
            r_other,
            cur_rk,
            cur_rv,
            stage,
            ..
        }) = self.frames.last_mut()
        else {
            return;
        };
        let (r_other, cur_rk, cur_rv) = (*r_other, *cur_rk, *cur_rv);
        if !unsafe { map_key_needs_custom_eq(pool.get(w, cur_rk), 0) } {
            let tmark = w.root_mark();
            let v_other = pool.get(w, r_other);
            let v_key = pool.get(w, cur_rk);
            let tr_other = w.push_root(v_other);
            let tr_key = w.push_root(v_key);
            let found = unsafe { map_lookup_seqlock_fast(w, tr_other, tr_key, hash) };
            w.pop_roots_to(tmark);
            if let Some(other_val) = found {
                let r_ov = pool.push(w, other_val);
                *stage = MapEntryStage::ComparingValue;
                self.pending_pair = Some((cur_rv, r_ov));
            } else {
                self.pending_res = Some(false);
            }
            return;
        }
        let tmark = w.root_mark();
        let v_other = pool.get(w, r_other);
        let tr_other = w.push_root(v_other);
        let (raw_cands, _snapshot_epoch) =
            unsafe { map_collect_seqlock_candidates_rooted(w, tr_other, hash) };
        w.pop_roots_to(tmark);
        let candidates = pool.push_pairs_from_raw(w, raw_cands);
        if candidates.is_empty() {
            self.pending_res = Some(false);
        } else {
            *stage = MapEntryStage::ProbingCandidates {
                candidates,
                cand_idx: 0,
            };
        }
    }

    fn step_map_frame(&mut self, w: &mut OSWorker, pool: &RootPool) -> Option<HookCall> {
        let Some(EqFrame::Map {
            r_entries,
            idx,
            limit,
            cur_rk,
            cur_rv,
            stage,
            ..
        }) = self.frames.last_mut()
        else {
            return None;
        };
        match stage {
            MapEntryStage::NextEntry => {
                while *idx < *limit {
                    let i = *idx;
                    *idx += 1;
                    let cur_entries_raw = value_as_raw_ptr(pool.get(w, *r_entries));
                    let cur_entries = unsafe {
                        ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                            cur_entries_raw.cast(),
                        ))
                    };
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { *cur_entries.as_ref().capacity() } as usize;
                    if i >= cur_cap {
                        *idx = *limit;
                        break;
                    }
                    let hashes = unsafe { map_entries_hashes_ptr_raw(cur_entries_raw, cur_cap) };
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec = unsafe { &*map_entries_records_ptr(cur_entries_raw).add(i) };
                    let (rk, rv) =
                        pool.push_pair(w, rec.key.get_relaxed(), rec.value.get_relaxed());
                    *cur_rk = rk;
                    *cur_rv = rv;

                    match unsafe { hash_value_fast(w, pool.get(w, rk)) } {
                        Ok(hash) => {
                            self.handle_map_key_hash_done(w, pool, Some(hash));
                            return None;
                        }
                        Err(FastHashErr::Unhashable(_)) => {
                            self.pending_res = Some(false);
                            return None;
                        }
                        Err(FastHashErr::NeedsResumable) => {
                            let mut hsub = Box::new(HashDriver::new(rk));
                            match hsub.step(w, pool, None) {
                                DriverStep::Call(c) => {
                                    *stage = MapEntryStage::HashingKey(hsub);
                                    return Some(c);
                                }
                                DriverStep::Done(res) => {
                                    self.handle_map_key_hash_done(w, pool, res.ok());
                                    return None;
                                }
                            }
                        }
                    }
                }
                self.frames.pop();
                self.pending_res = Some(true);
                None
            }
            MapEntryStage::HashingKey(_) | MapEntryStage::ComparingValue => unreachable!(),
            MapEntryStage::ProbingCandidates {
                candidates,
                cand_idx,
            } => {
                if *cand_idx >= candidates.len() {
                    self.pending_res = Some(false);
                    return None;
                }
                let ck = candidates[*cand_idx].0;
                let rk = *cur_rk;
                *cand_idx += 1;
                self.frames.push(EqFrame::CandidateBarrier);
                self.pending_pair = Some((ck, rk));
                None
            }
        }
    }
}

// ============================================================================
// Driver: MapOpDriver (All 6 Map Ops, `NB-34` Single-Lookup Set, `NB-57` Retry Cap)
// ============================================================================

#[derive(Clone, Copy)]
enum MapOpKind {
    Has,
    GetOrNull,
    Get,
    SetReturningPrev,
    Remove,
    GetOrInsert,
}

enum MapOpPhase {
    HashKey(HashDriver),
    Probe {
        hash: u32,
        retries: u32,
    },
    ReadCandidates {
        hash: u32,
        retries: u32,
        snapshot_epoch: u32,
        candidates: Vec<(usize, usize)>,
        cand_idx: usize,
        eq: EqDriver,
    },
    MutCandidates {
        hash: u32,
        retries: u32,
        saved_epoch: u32,
        first_insert_bucket: Option<usize>,
        candidates: Vec<(usize, Option<usize>, usize)>,
        cand_idx: usize,
        eq: EqDriver,
    },
    FormatMissingKey(HookExceptionFormatter),
}

struct MapOpDriver {
    kind: MapOpKind,
    r_map: usize,
    r_key: usize,
    r_val: usize,
    phase: MapOpPhase,
}

impl MapOpDriver {
    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        mut hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        loop {
            match &mut self.phase {
                MapOpPhase::HashKey(hsub) => match hsub.step(w, pool, hook_ret.take()) {
                    DriverStep::Call(c) => return DriverStep::Call(c),
                    DriverStep::Done(res) => {
                        if w.has_exception() {
                            return DriverStep::Done(Value::NULL);
                        }
                        match res {
                            Ok(hash) => {
                                self.phase = MapOpPhase::Probe { hash, retries: 0 };
                            }
                            Err(err) => {
                                w.throw_panic(RtPanic::UserPanic(&err));
                                return DriverStep::Done(match self.kind {
                                    MapOpKind::Has => Value::boolean(false),
                                    MapOpKind::GetOrNull
                                    | MapOpKind::Remove
                                    | MapOpKind::Get
                                    | MapOpKind::SetReturningPrev
                                    | MapOpKind::GetOrInsert => Value::NULL,
                                });
                            }
                        }
                    }
                },
                MapOpPhase::Probe { hash, retries } => {
                    let (hash, retries) = (*hash, *retries);
                    match self.kind {
                        MapOpKind::Has | MapOpKind::GetOrNull | MapOpKind::Get => {
                            let tmark = w.root_mark();
                            let v_map = pool.get(w, self.r_map);
                            let tr_map = w.push_root(v_map);
                            if !unsafe { map_key_needs_custom_eq(pool.get(w, self.r_key), 0) } {
                                let v_key = pool.get(w, self.r_key);
                                let tr_key = w.push_root(v_key);
                                let found =
                                    unsafe { map_lookup_seqlock_fast(w, tr_map, tr_key, hash) };
                                w.pop_roots_to(tmark);
                                return self.finish_read_outcome(w, pool, found);
                            }
                            let (raw_cands, snapshot_epoch) =
                                unsafe { map_collect_seqlock_candidates_rooted(w, tr_map, hash) };
                            w.pop_roots_to(tmark);
                            let candidates = pool.push_pairs_from_raw(w, raw_cands);
                            if candidates.is_empty() {
                                return self.finish_read_outcome(w, pool, None);
                            }
                            let ck0 = candidates[0].0;
                            self.phase = MapOpPhase::ReadCandidates {
                                hash,
                                retries,
                                snapshot_epoch,
                                candidates,
                                cand_idx: 0,
                                eq: EqDriver::new(ck0, self.r_key),
                            };
                        }
                        MapOpKind::SetReturningPrev
                        | MapOpKind::Remove
                        | MapOpKind::GetOrInsert => {
                            let tmark = w.root_mark();
                            let v_map = pool.get(w, self.r_map);
                            let tr_map = w.push_root(v_map);
                            let obj = unsafe { lock_container_rooted::<MapObject>(w, tr_map) };
                            #[allow(clippy::cast_possible_truncation)]
                            let cap = unsafe { *(*obj).entries.as_ref().capacity() } as usize;
                            if cap == 0 {
                                if matches!(self.kind, MapOpKind::Remove) {
                                    unsafe { unlock_container(obj) };
                                    w.pop_roots_to(tmark);
                                    return DriverStep::Done(Value::NULL);
                                }
                                unsafe { map_init_empty_locked(w, tr_map, obj) };
                                w.pop_roots_to(tmark);
                                continue;
                            }
                            if matches!(self.kind, MapOpKind::Remove) && unsafe { (*obj).len } == 0
                            {
                                unsafe { unlock_container(obj) };
                                w.pop_roots_to(tmark);
                                return DriverStep::Done(Value::NULL);
                            }
                            if !unsafe { map_key_needs_custom_eq(pool.get(w, self.r_key), 0) } {
                                let cur_key = pool.get(w, self.r_key);
                                let probe_res = unsafe { map_probe_locked(w, obj, cur_key, hash) };
                                if let Some(done) =
                                    self.apply_mut_locked(w, pool, tr_map, obj, hash, probe_res)
                                {
                                    w.pop_roots_to(tmark);
                                    return DriverStep::Done(done);
                                }
                                w.pop_roots_to(tmark);
                                continue;
                            }
                            let (raw_cands, first_insert_bucket, saved_epoch) =
                                unsafe { map_collect_locked_candidates(obj, hash) };
                            if raw_cands.is_empty() {
                                if let Some(done) = self.apply_mut_locked(
                                    w,
                                    pool,
                                    tr_map,
                                    obj,
                                    hash,
                                    Err(first_insert_bucket),
                                ) {
                                    w.pop_roots_to(tmark);
                                    return DriverStep::Done(done);
                                }
                                w.pop_roots_to(tmark);
                                continue;
                            }
                            // Unlock BEFORE invoking any custom `Equals` hook!
                            unsafe { unlock_container(obj) };
                            let tmp: Vec<(usize, Option<usize>, usize)> = raw_cands
                                .into_iter()
                                .map(|(ei, bi, k)| (ei, bi, w.push_root(k)))
                                .collect();
                            let mut candidates = Vec::with_capacity(tmp.len());
                            for (ei, bi, tk) in tmp {
                                candidates.push((ei, bi, pool.push(w, w.get_root(tk))));
                            }
                            w.pop_roots_to(tmark);
                            let ck0 = candidates[0].2;
                            self.phase = MapOpPhase::MutCandidates {
                                hash,
                                retries,
                                saved_epoch,
                                first_insert_bucket,
                                candidates,
                                cand_idx: 0,
                                eq: EqDriver::new(ck0, self.r_key),
                            };
                        }
                    }
                }
                MapOpPhase::ReadCandidates {
                    hash,
                    retries,
                    snapshot_epoch,
                    candidates,
                    cand_idx,
                    eq,
                } => match eq.step(w, pool, hook_ret.take()) {
                    DriverStep::Call(c) => return DriverStep::Call(c),
                    DriverStep::Done(matched) => {
                        if w.has_exception() {
                            return DriverStep::Done(Value::NULL);
                        }
                        let map_ptr = value_as_raw_ptr(pool.get(w, self.r_map)).cast::<MapObject>();
                        let cur_epoch = unsafe { (*map_ptr).epoch.load(Ordering::Acquire) };
                        if cur_epoch != *snapshot_epoch {
                            let next_retries = *retries + 1;
                            if next_retries > MAX_MAP_HOOK_RETRIES {
                                w.throw_panic(RtPanic::UserPanic(
                                    "Map mutated concurrently or recursively during key equality comparison",
                                ));
                                return SubStep::Done(match self.kind {
                                    MapOpKind::Has => Value::boolean(false),
                                    MapOpKind::GetOrNull
                                    | MapOpKind::Remove
                                    | MapOpKind::Get
                                    | MapOpKind::SetReturningPrev
                                    | MapOpKind::GetOrInsert => Value::NULL,
                                });
                            }
                            let hash = *hash;
                            self.phase = MapOpPhase::Probe {
                                hash,
                                retries: next_retries,
                            };
                            continue;
                        }
                        if matched {
                            let found_val = pool.get(w, candidates[*cand_idx].1);
                            return self.finish_read_outcome(w, pool, Some(found_val));
                        }
                        *cand_idx += 1;
                        if *cand_idx >= candidates.len() {
                            return self.finish_read_outcome(w, pool, None);
                        }
                        let ck = candidates[*cand_idx].0;
                        *eq = EqDriver::new(ck, self.r_key);
                    }
                },
                MapOpPhase::MutCandidates {
                    hash,
                    retries,
                    saved_epoch,
                    first_insert_bucket,
                    candidates,
                    cand_idx,
                    eq,
                } => match eq.step(w, pool, hook_ret.take()) {
                    DriverStep::Call(c) => return DriverStep::Call(c),
                    DriverStep::Done(matched) => {
                        if w.has_exception() {
                            return DriverStep::Done(Value::NULL);
                        }
                        let probe_res = if matched {
                            let (ei, bi, _) = candidates[*cand_idx];
                            Some(Ok((ei, bi)))
                        } else {
                            *cand_idx += 1;
                            if *cand_idx < candidates.len() {
                                let ck = candidates[*cand_idx].2;
                                *eq = EqDriver::new(ck, self.r_key);
                                None
                            } else {
                                Some(Err(*first_insert_bucket))
                            }
                        };
                        let Some(probe_res) = probe_res else {
                            continue;
                        };
                        let (hash, retries, saved_epoch) = (*hash, *retries, *saved_epoch);
                        let tmark = w.root_mark();
                        let v_map = pool.get(w, self.r_map);
                        let tr_map = w.push_root(v_map);
                        let obj = unsafe { lock_container_rooted::<MapObject>(w, tr_map) };
                        if unsafe { (*obj).epoch.load(Ordering::Relaxed) } != saved_epoch {
                            unsafe { unlock_container(obj) };
                            w.pop_roots_to(tmark);
                            let next_retries = retries + 1;
                            if next_retries > MAX_MAP_HOOK_RETRIES {
                                w.throw_panic(RtPanic::UserPanic(
                                    "Map mutated concurrently or recursively during key equality comparison",
                                ));
                                return DriverStep::Done(Value::NULL);
                            }
                            self.phase = MapOpPhase::Probe {
                                hash,
                                retries: next_retries,
                            };
                            continue;
                        }
                        if let Some(done) =
                            self.apply_mut_locked(w, pool, tr_map, obj, hash, probe_res)
                        {
                            w.pop_roots_to(tmark);
                            return DriverStep::Done(done);
                        }
                        w.pop_roots_to(tmark);
                        self.phase = MapOpPhase::Probe { hash, retries };
                    }
                },
                MapOpPhase::FormatMissingKey(fmt) => {
                    let Some(ret) = hook_ret.take() else {
                        return DriverStep::Done(Value::NULL);
                    };
                    match fmt.resume(w, pool, ret) {
                        HookFormatResume::NeedCall(c) => return DriverStep::Call(c),
                        HookFormatResume::Cancelled => return DriverStep::Done(Value::NULL),
                        HookFormatResume::Ready(k_str) => {
                            w.throw_panic(RtPanic::MapKeyNotFound { key: &k_str });
                            return DriverStep::Done(Value::NULL);
                        }
                    }
                }
            }
        }
    }

    fn finish_read_outcome(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        found: Option<Value>,
    ) -> DriverStep<Value> {
        match (self.kind, found) {
            (MapOpKind::Has, Some(_)) => DriverStep::Done(Value::boolean(true)),
            (MapOpKind::Has, None) => DriverStep::Done(Value::boolean(false)),
            (MapOpKind::GetOrNull | MapOpKind::Get, Some(v)) => DriverStep::Done(v),
            (MapOpKind::GetOrNull, None) => DriverStep::Done(Value::NULL),
            (MapOpKind::Get, None) => {
                match HookExceptionFormatter::start_rooted(w, pool, self.r_key, "<key>") {
                    HookFormatStart::Ready(k_str) => {
                        w.throw_panic(RtPanic::MapKeyNotFound { key: &k_str });
                        DriverStep::Done(Value::NULL)
                    }
                    HookFormatStart::NeedCall(c, fmt) => {
                        self.phase = MapOpPhase::FormatMissingKey(fmt);
                        DriverStep::Call(c)
                    }
                    HookFormatStart::Cancelled => DriverStep::Done(Value::NULL),
                }
            }
            _ => unreachable!(),
        }
    }

    fn apply_mut_locked(
        &self,
        w: &mut OSWorker,
        pool: &RootPool,
        tr_map: usize,
        obj: *mut MapObject,
        hash: u32,
        probe_res: Result<(usize, Option<usize>), Option<usize>>,
    ) -> Option<Value> {
        let cur_key = pool.get(w, self.r_key);
        let res = match self.kind {
            MapOpKind::SetReturningPrev => {
                let cur_val = pool.get(w, self.r_val);
                unsafe { map_finish_set_locked(w, obj, cur_key, cur_val, hash, probe_res) }
            }
            MapOpKind::Remove => {
                return Some(unsafe { map_finish_remove_locked(w, obj, probe_res) });
            }
            MapOpKind::GetOrInsert => {
                let cur_def = pool.get(w, self.r_val);
                unsafe {
                    map_finish_get_or_insert_locked(w, obj, cur_key, cur_def, hash, probe_res)
                }
            }
            _ => unreachable!(),
        };
        match res {
            Ok(v) => Some(v),
            Err(Some(next_cap)) => {
                if !unsafe { map_rehash_locked(w, tr_map, obj, next_cap) } {
                    Some(Value::NULL)
                } else {
                    None
                }
            }
            Err(None) => Some(Value::NULL),
        }
    }
}

// ============================================================================
// Driver: CompareDriver (`baml._compare_structural_default`)
// ============================================================================

enum CompareFrame {
    Tuple {
        r_l: usize,
        r_r: usize,
        idx: usize,
    },
    Array {
        r_l: usize,
        r_r: usize,
        idx: usize,
    },
    Instance {
        r_l: usize,
        r_r: usize,
        type_args: usize,
        field_count: usize,
        idx: usize,
    },
}

struct CompareDriver {
    ordering_enum: Option<ThinPtr<EnumObject>>,
    compare_iface: Option<ThinPtr<InterfaceObject>>,
    frames: Vec<CompareFrame>,
    active: Vec<(usize, usize)>,
    pending: Option<(usize, usize, bool)>,
}

impl CompareDriver {
    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        if let Some(ret) = hook_ret
            && let Some(ord) = ordering_from_baml_value(ret)
            && ord != StdOrdering::Equal
        {
            return DriverStep::Done(ordering_to_baml_value(w, self.ordering_enum, ord));
        }

        loop {
            if let Some((r_l, r_r, allow_custom)) = self.pending.take() {
                // Delegate leaves, cycles, and non-hooked subtrees to `compare_structural_depth_fast`.
                let tmark = w.root_mark();
                let mut active_roots = pool.push_active_pair_roots(w, &self.active);
                let vl = pool.get(w, r_l);
                let vr = pool.get(w, r_r);
                let fast = unsafe {
                    compare_structural_depth_fast(
                        w,
                        self.compare_iface,
                        vl,
                        vr,
                        &mut active_roots,
                        allow_custom,
                        self.frames.len(),
                    )
                };
                w.pop_roots_to(tmark);
                if let Ok(ord) = fast {
                    if w.has_exception() {
                        return DriverStep::Done(Value::NULL);
                    }
                    if ord != StdOrdering::Equal {
                        return DriverStep::Done(ordering_to_baml_value(
                            w,
                            self.ordering_enum,
                            ord,
                        ));
                    }
                    continue;
                }

                // Only custom `Compare.cmp` or same-layout containers (Tuple / Array / Instance)
                // can return `NeedsResumable`.
                let (Some(ul_v), Some(ur_v)) = (
                    unwrap_cells(pool.get(w, r_l)),
                    unwrap_cells(pool.get(w, r_r)),
                ) else {
                    continue;
                };
                let (ul, ur) = pool.push_pair(w, ul_v, ur_v);
                if allow_custom
                    && unsafe {
                        resolve_custom_interface_method(w, pool.get(w, ul), self.compare_iface, 0)
                            .is_some()
                    }
                {
                    let Some(call) = (unsafe {
                        resolve_virtual_hook_call(w, pool, ul, self.compare_iface, 0, Some(ur))
                    }) else {
                        return DriverStep::Done(Value::NULL);
                    };
                    return DriverStep::Call(call);
                }

                self.active.push((ul, ur));
                match unsafe { value_layout(pool.get(w, ul)) } {
                    Some(ObjectLayout::Tuple) => {
                        self.frames.push(CompareFrame::Tuple {
                            r_l: ul,
                            r_r: ur,
                            idx: 0,
                        });
                    }
                    Some(ObjectLayout::Array) => {
                        self.frames.push(CompareFrame::Array {
                            r_l: ul,
                            r_r: ur,
                            idx: 0,
                        });
                    }
                    Some(ObjectLayout::Instance) => {
                        let ia = unsafe {
                            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(pool.get(w, ul)).cast(),
                            ))
                        };
                        let ca_ref = unsafe { ia.as_ref().class().as_ref() };
                        self.frames.push(CompareFrame::Instance {
                            r_l: ul,
                            r_r: ur,
                            type_args: usize::from(*ca_ref.type_args()),
                            field_count: usize::from(*ca_ref.field_count()),
                            idx: 0,
                        });
                    }
                    _ => unreachable!("compare_structural_depth_fast handles all other layouts"),
                }
                continue;
            }

            let Some(top) = self.frames.last_mut() else {
                return DriverStep::Done(ordering_to_baml_value(
                    w,
                    self.ordering_enum,
                    StdOrdering::Equal,
                ));
            };
            match top {
                CompareFrame::Tuple { r_l, r_r, idx } => {
                    let cur_l = value_as_raw_ptr(pool.get(w, *r_l));
                    let cur_r = value_as_raw_ptr(pool.get(w, *r_r));
                    let ta = unsafe {
                        ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(cur_l.cast()))
                    };
                    let tb = unsafe {
                        ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(cur_r.cast()))
                    };
                    let len_a = unsafe { *ta.as_ref().len() } as usize;
                    let len_b = unsafe { *tb.as_ref().len() } as usize;
                    if *idx >= len_a.min(len_b) {
                        self.frames.pop();
                        self.active.pop();
                        let ord = len_a.cmp(&len_b);
                        if ord != StdOrdering::Equal {
                            return DriverStep::Done(ordering_to_baml_value(
                                w,
                                self.ordering_enum,
                                ord,
                            ));
                        }
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let ea = unsafe { (*tuple_data_ptr(cur_l).add(i)).value };
                        let eb = unsafe { (*tuple_data_ptr(cur_r).add(i)).value };
                        let (rl, rr) = pool.push_pair(w, ea, eb);
                        self.pending = Some((rl, rr, true));
                    }
                }
                CompareFrame::Array { r_l, r_r, idx } => {
                    let cur_l = value_as_raw_ptr(pool.get(w, *r_l)).cast::<ArrayObject>();
                    let cur_r = value_as_raw_ptr(pool.get(w, *r_r)).cast::<ArrayObject>();
                    let (len_a, sta) = unsafe { snapshot_array_len_and_storage(cur_l) };
                    let (len_b, stb) = unsafe { snapshot_array_len_and_storage(cur_r) };
                    if *idx >= len_a.min(len_b) {
                        self.frames.pop();
                        self.active.pop();
                        let ord = len_a.cmp(&len_b);
                        if ord != StdOrdering::Equal {
                            return DriverStep::Done(ordering_to_baml_value(
                                w,
                                self.ordering_enum,
                                ord,
                            ));
                        }
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let da =
                            unsafe { array_storage_data_ptr(sta.addr().as_ptr().cast::<u8>()) };
                        let db =
                            unsafe { array_storage_data_ptr(stb.addr().as_ptr().cast::<u8>()) };
                        let ea = unsafe { (*da.add(i)).get_relaxed() };
                        let eb = unsafe { (*db.add(i)).get_relaxed() };
                        let (rl, rr) = pool.push_pair(w, ea, eb);
                        self.pending = Some((rl, rr, true));
                    }
                }
                CompareFrame::Instance {
                    r_l,
                    r_r,
                    type_args,
                    field_count,
                    idx,
                } => {
                    if *idx >= *field_count {
                        self.frames.pop();
                        self.active.pop();
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_l = value_as_raw_ptr(pool.get(w, *r_l));
                        let cur_r = value_as_raw_ptr(pool.get(w, *r_r));
                        let fl = unsafe {
                            (*instance_slots_ptr(cur_l).add(*type_args + i)).get_relaxed()
                        };
                        let fr = unsafe {
                            (*instance_slots_ptr(cur_r).add(*type_args + i)).get_relaxed()
                        };
                        let (rl, rr) = pool.push_pair(w, fl, fr);
                        self.pending = Some((rl, rr, true));
                    }
                }
            }
        }
    }
}

// ============================================================================
// Driver: HashStructuralDriver (`baml._hash_structural_default`)
// ============================================================================

enum HashStructFrame {
    PopActive,
    Array {
        r_arr: usize,
        idx: usize,
        len: usize,
    },
    Instance {
        r_inst: usize,
        type_args: usize,
        field_count: usize,
        idx: usize,
    },
    Tuple {
        r_tup: usize,
        idx: usize,
        len: usize,
    },
    Map {
        entries: Vec<(usize, usize)>,
        idx: usize,
        stage: u8, // 0 = start entry (hash key), 1 = hash val, 2 = finish entry
        entry_hashes: Vec<u64>,
        saved_r_state: usize,
        saved_buf: Vec<u8>,
        cur_r_entry_hasher: usize,
    },
}

struct HashStructuralDriver {
    hasher_iface: Option<ThinPtr<InterfaceObject>>,
    equals_iface: Option<ThinPtr<InterfaceObject>>,
    r_state: usize,
    buf: Vec<u8>,
    frames: Vec<HashStructFrame>,
    active: Vec<usize>,
    pending: Option<(usize, bool)>,
    pending_custom_hash_r_val: Option<usize>,
    finishing_flush: bool,
}

impl HashStructuralDriver {
    fn flush_buf(&mut self, w: &mut OSWorker, pool: &RootPool) -> Option<HookCall> {
        if self.buf.is_empty() {
            return None;
        }
        let bytes_val = w.alloc_bytes_val(&self.buf);
        self.buf.clear();
        let cur_state = pool.get(w, self.r_state);
        if unsafe { is_default_hasher(w, cur_state) } {
            unsafe { write_default_hasher_via_class(w, cur_state, bytes_val) };
            return None;
        }
        let r_bytes = pool.push(w, bytes_val);
        unsafe {
            resolve_virtual_hook_call(w, pool, self.r_state, self.hasher_iface, 0, Some(r_bytes))
        }
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        _hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        if self.finishing_flush {
            return DriverStep::Done(Value::NULL);
        }
        if let Some(r_val) = self.pending_custom_hash_r_val.take() {
            let Some(hash_idx) = find_equals_hash_method_idx(self.equals_iface) else {
                return DriverStep::Done(Value::NULL);
            };
            let Some(call) = (unsafe {
                resolve_virtual_hook_call(
                    w,
                    pool,
                    r_val,
                    self.equals_iface,
                    u32::try_from(hash_idx).expect("Equals.hash method index fits u32"),
                    Some(self.r_state),
                )
            }) else {
                return DriverStep::Done(Value::NULL);
            };
            return DriverStep::Call(call);
        }

        loop {
            if let Some((r_val, allow_custom)) = self.pending.take() {
                let depth = self
                    .frames
                    .iter()
                    .filter(|f| !matches!(f, HashStructFrame::PopActive))
                    .count();
                // Delegate leaves, cycles, and non-hooked subtrees to `hash_structural_depth_fast`.
                let saved_buf_len = self.buf.len();
                let tmark = w.root_mark();
                let mut active_roots = pool.push_active_roots(w, &self.active);
                let val = pool.get(w, r_val);
                let fast = unsafe {
                    hash_structural_depth_fast(
                        w,
                        self.equals_iface,
                        val,
                        &mut self.buf,
                        &mut active_roots,
                        allow_custom,
                        depth,
                    )
                };
                w.pop_roots_to(tmark);
                match fast {
                    Ok(true) => continue,
                    Ok(false) => return DriverStep::Done(Value::NULL),
                    Err(NeedsResumable) => self.buf.truncate(saved_buf_len),
                }

                // Only containers or custom `Equals.hash` overrides can return `NeedsResumable`.
                let val = pool.get(w, r_val);
                let layout = unsafe { value_layout(val) };
                let is_container = matches!(
                    layout,
                    Some(
                        ObjectLayout::Cell
                            | ObjectLayout::Array
                            | ObjectLayout::Map
                            | ObjectLayout::Instance
                            | ObjectLayout::Tuple
                    )
                );
                if is_container {
                    self.active.push(r_val);
                    self.frames.push(HashStructFrame::PopActive);
                }

                if layout == Some(ObjectLayout::Cell) {
                    let inner = unsafe {
                        (*value_as_raw_ptr(val).cast::<CellObject>())
                            .value
                            .get_relaxed()
                    };
                    self.pending = Some((pool.push(w, inner), allow_custom));
                    continue;
                }

                if allow_custom
                    && matches!(
                        layout,
                        Some(
                            ObjectLayout::Instance
                                | ObjectLayout::RustInstance
                                | ObjectLayout::EnumVariant
                        )
                    )
                    && let Some(hash_idx) = find_equals_hash_method_idx(self.equals_iface)
                    && unsafe {
                        resolve_custom_interface_method(
                            w,
                            pool.get(w, r_val),
                            self.equals_iface,
                            hash_idx,
                        )
                        .is_some()
                    }
                {
                    if let Some(flush_call) = self.flush_buf(w, pool) {
                        self.pending_custom_hash_r_val = Some(r_val);
                        return DriverStep::Call(flush_call);
                    }
                    if w.has_exception() {
                        return DriverStep::Done(Value::NULL);
                    }
                    let Some(call) = (unsafe {
                        resolve_virtual_hook_call(
                            w,
                            pool,
                            r_val,
                            self.equals_iface,
                            u32::try_from(hash_idx).expect("Equals.hash method index fits u32"),
                            Some(self.r_state),
                        )
                    }) else {
                        return DriverStep::Done(Value::NULL);
                    };
                    return DriverStep::Call(call);
                }

                let val = pool.get(w, r_val);
                match layout {
                    Some(ObjectLayout::Array) => {
                        let cur_arr = value_as_raw_ptr(val).cast::<ArrayObject>();
                        let (len, _) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                        push_framed_hash_bytes(&mut self.buf, 7, &(len as u64).to_le_bytes());
                        self.frames.push(HashStructFrame::Array {
                            r_arr: r_val,
                            idx: 0,
                            len,
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        let entries = pool.push_map_entries_snapshot(w, val);
                        let saved_buf = std::mem::take(&mut self.buf);
                        let saved_r_state = self.r_state;
                        self.frames.push(HashStructFrame::Map {
                            entries,
                            idx: 0,
                            stage: 0,
                            entry_hashes: Vec::new(),
                            saved_r_state,
                            saved_buf,
                            cur_r_entry_hasher: 0,
                        });
                    }
                    Some(ObjectLayout::Instance) => {
                        let raw = value_as_raw_ptr(val);
                        let inst = unsafe {
                            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                        };
                        let cls_ref = unsafe { inst.as_ref().class().as_ref() };
                        let type_tag = cls_ref.type_tag().raw().cast_signed();
                        let type_args = usize::from(*cls_ref.type_args());
                        let field_count = usize::from(*cls_ref.field_count());
                        push_framed_hash_bytes(&mut self.buf, 9, &type_tag.to_le_bytes());
                        self.buf
                            .extend_from_slice(&(field_count as u64).to_le_bytes());
                        self.frames.push(HashStructFrame::Instance {
                            r_inst: r_val,
                            type_args,
                            field_count,
                            idx: 0,
                        });
                    }
                    Some(ObjectLayout::Tuple) => {
                        let raw = value_as_raw_ptr(val);
                        let tup = unsafe {
                            ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                        };
                        let len = unsafe { *tup.as_ref().len() } as usize;
                        push_framed_hash_bytes(&mut self.buf, 11, &(len as u64).to_le_bytes());
                        self.frames.push(HashStructFrame::Tuple {
                            r_tup: r_val,
                            idx: 0,
                            len,
                        });
                    }
                    _ => unreachable!("hash_structural_depth_fast handles all other layouts"),
                }
                continue;
            }

            let Some(top) = self.frames.last_mut() else {
                if let Some(call) = self.flush_buf(w, pool) {
                    self.finishing_flush = true;
                    return DriverStep::Call(call);
                }
                return DriverStep::Done(Value::NULL);
            };
            match top {
                HashStructFrame::PopActive => {
                    self.frames.pop();
                    self.active.pop();
                }
                HashStructFrame::Array { r_arr, idx, len } => {
                    let cur_arr = value_as_raw_ptr(pool.get(w, *r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if *idx >= *len || *idx >= cur_len {
                        self.frames.pop();
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let data =
                            unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                        let elem = unsafe { (*data.add(i)).get_relaxed() };
                        self.pending = Some((pool.push(w, elem), true));
                    }
                }
                HashStructFrame::Instance {
                    r_inst,
                    type_args,
                    field_count,
                    idx,
                } => {
                    if *idx >= *field_count {
                        self.frames.pop();
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                        let fv = unsafe {
                            (*instance_slots_ptr(cur_raw).add(*type_args + i)).get_relaxed()
                        };
                        self.pending = Some((pool.push(w, fv), true));
                    }
                }
                HashStructFrame::Tuple { r_tup, idx, len } => {
                    if *idx >= *len {
                        self.frames.pop();
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_tup));
                        let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                        self.pending = Some((pool.push(w, elem), true));
                    }
                }
                HashStructFrame::Map {
                    entries,
                    idx,
                    stage,
                    entry_hashes,
                    saved_r_state,
                    saved_buf,
                    cur_r_entry_hasher,
                } => {
                    if *stage == 0 {
                        if *idx >= entries.len() {
                            entry_hashes.sort_unstable();
                            let mut map_bytes = Vec::with_capacity(entry_hashes.len() * 8);
                            for &h in entry_hashes.iter() {
                                map_bytes.extend_from_slice(&h.to_le_bytes());
                            }
                            self.r_state = *saved_r_state;
                            self.buf = std::mem::take(saved_buf);
                            push_framed_hash_bytes(&mut self.buf, 8, &map_bytes);
                            self.frames.pop();
                        } else {
                            let eh = unsafe { new_default_hasher_via_class(w) };
                            if w.has_exception() || eh.is_null() {
                                self.r_state = *saved_r_state;
                                return DriverStep::Done(Value::NULL);
                            }
                            let r_eh = pool.push(w, eh);
                            *cur_r_entry_hasher = r_eh;
                            self.r_state = r_eh;
                            self.buf.clear();
                            *stage = 1;
                            self.pending = Some((entries[*idx].0, true));
                        }
                    } else if *stage == 1 {
                        *stage = 2;
                        self.pending = Some((entries[*idx].1, true));
                    } else {
                        // Flush buffered bytes directly into `DefaultHasher` and finish.
                        let eh_r = *cur_r_entry_hasher;
                        if !self.buf.is_empty() {
                            let bytes_val = w.alloc_bytes_val(&self.buf);
                            self.buf.clear();
                            let eh_val = pool.get(w, eh_r);
                            unsafe { write_default_hasher_via_class(w, eh_val, bytes_val) };
                        }
                        if w.has_exception() {
                            self.r_state = *saved_r_state;
                            return DriverStep::Done(Value::NULL);
                        }
                        let eh_val = pool.get(w, eh_r);
                        let fin = unsafe { finish_default_hasher_via_class(w, eh_val) };
                        if w.has_exception() {
                            self.r_state = *saved_r_state;
                            return DriverStep::Done(Value::NULL);
                        }
                        entry_hashes.push(fin.as_int().unwrap_or(0).cast_unsigned());
                        *idx += 1;
                        *stage = 0;
                    }
                }
            }
        }
    }
}

// ============================================================================
// Owned Type Representation (`Send + 'static`) for JSON Drivers
// ============================================================================

#[derive(Clone)]
enum OwnedJsonTy {
    Realized(RealizedTy<TypeHead>),
    Template(TyTemplate<TypeHead>),
    Dynamic,
}

impl OwnedJsonTy {
    fn from_ptr(ty: *const TypeObject) -> Self {
        if ty.is_null() {
            Self::Dynamic
        } else {
            Self::Realized(unsafe { (*ty).ty.clone() })
        }
    }

    fn as_borrowed(&self) -> JsonTy<'_> {
        match self {
            Self::Realized(r) => JsonTy::Realized(r),
            Self::Template(t) => JsonTy::Template(t),
            Self::Dynamic => JsonTy::Dynamic,
        }
    }

    fn unwrap_nullable(&self) -> Self {
        match unwrap_nullable_jty(self.as_borrowed()) {
            JsonTy::Realized(r) => Self::Realized(r.clone()),
            JsonTy::Template(t) => Self::Template(t.clone()),
            JsonTy::Dynamic => Self::Dynamic,
        }
    }
}

// ============================================================================
// Driver: JsonDecodeDriver (`baml.json.parse` / `parse_structural` / `cli_entry`)
// ============================================================================

struct DecodeTask {
    node: serde_json::Value,
    ty: OwnedJsonTy,
    type_args: Vec<OwnedJsonTy>,
    enclosing_pkg: Option<ThinPtr<PackageObject>>,
    skip_top_custom_hook: bool,
}

enum DecodeFrame {
    Class {
        class: ThinPtr<ClassObject>,
        r_inst: usize,
        obj_map: serde_json::Map<String, serde_json::Value>,
        field_idx: usize,
        cur_field_slot: usize,
        cur_lookup_name: String,
        child_type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    },
    Array {
        r_arr: usize,
        items: std::vec::IntoIter<serde_json::Value>,
        cur_idx: usize,
        elem_ty: OwnedJsonTy,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    },
    Map {
        r_map: usize,
        entries: serde_json::map::IntoIter,
        cur_key_str: String,
        cur_r_key: usize,
        key_ty: OwnedJsonTy,
        val_ty: OwnedJsonTy,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    },
    Tuple {
        elem_roots: Vec<usize>,
        items: std::vec::IntoIter<serde_json::Value>,
        elem_tys: Vec<OwnedJsonTy>,
        cur_idx: usize,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    },
    Union {
        node: serde_json::Value,
        members: Vec<OwnedJsonTy>,
        next_idx: usize,
        last_err: String,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    },
    AfterFromJsonHook,
    FormatHookException(HookExceptionFormatter),
}

struct JsonDecodeDriver {
    frames: Vec<DecodeFrame>,
    pending_task: Option<DecodeTask>,
    pending_res: Option<Result<usize, DecodeErr>>,
}

impl JsonDecodeDriver {
    fn new(node: serde_json::Value, ty: OwnedJsonTy, skip_top_custom_hook: bool) -> Self {
        Self {
            frames: Vec::new(),
            pending_task: Some(DecodeTask {
                node,
                ty,
                type_args: Vec::new(),
                enclosing_pkg: None,
                skip_top_custom_hook,
            }),
            pending_res: None,
        }
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        if let Some(ret) = hook_ret {
            match self.frames.last_mut() {
                Some(DecodeFrame::AfterFromJsonHook) => {
                    self.frames.pop();
                    if let Some((exc, ctx)) = w.take_exception() {
                        if let Some(decoded) = unsafe { extract_decode_error_instance(w, exc) } {
                            self.pending_res = Some(Err(decoded));
                        } else {
                            match HookExceptionFormatter::start_caught(
                                w,
                                pool,
                                exc,
                                ctx,
                                "from_json threw an exception",
                            ) {
                                HookFormatStart::Cancelled => return DriverStep::Done(Value::NULL),
                                HookFormatStart::Ready(msg) => {
                                    self.pending_res = Some(Err(DecodeErr::new(msg)));
                                }
                                HookFormatStart::NeedCall(c, fmt) => {
                                    self.frames.push(DecodeFrame::FormatHookException(fmt));
                                    return DriverStep::Call(c);
                                }
                            }
                        }
                    } else {
                        self.pending_res = Some(Ok(pool.push(w, ret)));
                    }
                }
                Some(DecodeFrame::FormatHookException(fmt)) => match fmt.resume(w, pool, ret) {
                    HookFormatResume::Cancelled => return DriverStep::Done(Value::NULL),
                    HookFormatResume::NeedCall(c) => return DriverStep::Call(c),
                    HookFormatResume::Ready(msg) => {
                        self.frames.pop();
                        self.pending_res = Some(Err(DecodeErr::new(msg)));
                    }
                },
                _ => return DriverStep::Done(Value::NULL),
            }
        }

        loop {
            if let Some(res) = self.pending_res.take() {
                let Some(top) = self.frames.last_mut() else {
                    return match res {
                        Ok(r_val) => DriverStep::Done(pool.get(w, r_val)),
                        Err(err) => {
                            throw_json_decode_error(w, &err);
                            DriverStep::Done(Value::NULL)
                        }
                    };
                };
                match (top, res) {
                    (
                        DecodeFrame::Class {
                            class,
                            r_inst,
                            cur_field_slot,
                            ..
                        },
                        Ok(r_fv),
                    ) => {
                        let type_args = usize::from(unsafe { *class.as_ref().type_args() });
                        let fv = pool.get(w, r_fv);
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                        w.heap().store_slot(
                            w.no_gc(),
                            unsafe {
                                &*instance_slots_ptr(cur_raw).add(type_args + *cur_field_slot)
                            },
                            fv,
                        );
                    }
                    (
                        DecodeFrame::Class {
                            cur_lookup_name, ..
                        },
                        Err(e),
                    ) => {
                        let name = std::mem::take(cur_lookup_name);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_field(&name)));
                        continue;
                    }
                    (DecodeFrame::Array { r_arr, .. }, Ok(r_elem)) => {
                        let arr = pool.get(w, *r_arr);
                        let elem = pool.get(w, r_elem);
                        unsafe { array_push(w, arr, elem) };
                    }
                    (DecodeFrame::Array { cur_idx, .. }, Err(e)) => {
                        let idx = cur_idx.saturating_sub(1);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_index(idx)));
                        continue;
                    }
                    (
                        DecodeFrame::Map {
                            r_map,
                            cur_key_str,
                            cur_r_key,
                            ..
                        },
                        Ok(r_val),
                    ) => {
                        let cur_map = pool.get(w, *r_map);
                        let cur_key = pool.get(w, *cur_r_key);
                        let cur_val = pool.get(w, r_val);
                        unsafe { map_set(w, cur_map, cur_key, cur_val) };
                        if let Some((exc, _)) = w.take_exception() {
                            let msg = unsafe { format_value_fast(w, exc, false) }
                                .unwrap_or_else(|_| "map key insertion failed".to_string());
                            let k = std::mem::take(cur_key_str);
                            self.frames.pop();
                            self.pending_res = Some(Err(DecodeErr::new(msg).prepend_key(&k)));
                            continue;
                        }
                    }
                    (DecodeFrame::Map { cur_key_str, .. }, Err(e)) => {
                        let k = std::mem::take(cur_key_str);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_key(&k)));
                        continue;
                    }
                    (DecodeFrame::Tuple { elem_roots, .. }, Ok(r_elem)) => {
                        elem_roots.push(r_elem);
                    }
                    (DecodeFrame::Tuple { cur_idx, .. }, Err(e)) => {
                        let idx = cur_idx.saturating_sub(1);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_index(idx)));
                        continue;
                    }
                    (DecodeFrame::Union { .. }, Ok(r_val)) => {
                        self.frames.pop();
                        self.pending_res = Some(Ok(r_val));
                        continue;
                    }
                    (DecodeFrame::Union { last_err, .. }, Err(e)) => {
                        let _ = w.take_exception();
                        *last_err = e.into_display_string();
                    }
                    (DecodeFrame::AfterFromJsonHook | DecodeFrame::FormatHookException(_), _) => {
                        unreachable!()
                    }
                }
            }

            if let Some(task) = self.pending_task.take() {
                if let Some(call) = self.start_task(w, pool, task) {
                    return DriverStep::Call(call);
                }
                continue;
            }

            let Some(top) = self.frames.last_mut() else {
                return DriverStep::Done(Value::NULL);
            };
            match top {
                DecodeFrame::Class {
                    class,
                    r_inst,
                    obj_map,
                    field_idx,
                    cur_field_slot,
                    cur_lookup_name,
                    child_type_args,
                    enclosing_pkg,
                } => {
                    let cls_ref = unsafe { class.as_ref() };
                    let fields = cls_ref.fields();
                    let type_args_count = usize::from(*cls_ref.type_args());
                    let mut queued = false;
                    let mut missing_err: Option<DecodeErr> = None;
                    while *field_idx < fields.len() {
                        let i = *field_idx;
                        *field_idx += 1;
                        let field = &fields[i];
                        if field.attrs.skip {
                            continue;
                        }
                        let field_name: &str = &field.name;
                        let lookup_name: &str = field
                            .attrs
                            .json_rename
                            .as_deref()
                            .or(field.attrs.alias.as_deref())
                            .unwrap_or(field_name);
                        let borrowed_args: Vec<JsonTy<'_>> = child_type_args
                            .iter()
                            .map(OwnedJsonTy::as_borrowed)
                            .collect();
                        let field_jty = JsonTy::Template(&field.ty);
                        if let Some(field_node) = obj_map.remove(lookup_name).or_else(|| {
                            if lookup_name != field_name {
                                obj_map.remove(field_name)
                            } else {
                                None
                            }
                        }) {
                            *cur_field_slot = i;
                            *cur_lookup_name = lookup_name.to_string();
                            self.pending_task = Some(DecodeTask {
                                node: field_node,
                                ty: OwnedJsonTy::Template(field.ty.clone()),
                                type_args: child_type_args.clone(),
                                enclosing_pkg: *enclosing_pkg,
                                skip_top_custom_hook: false,
                            });
                            queued = true;
                            break;
                        } else if ty_accepts_null(field_jty, &borrowed_args) {
                            let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                            w.heap().store_slot(
                                w.no_gc(),
                                unsafe { &*instance_slots_ptr(cur_raw).add(type_args_count + i) },
                                Value::NULL,
                            );
                        } else {
                            missing_err = Some(
                                DecodeErr::new(format!(
                                    "missing required field `{lookup_name}` on class `{}`",
                                    &**cls_ref.name()
                                ))
                                .prepend_field(lookup_name),
                            );
                            break;
                        }
                    }
                    if let Some(err) = missing_err {
                        self.frames.pop();
                        self.pending_res = Some(Err(err));
                    } else if !queued {
                        let r_out = *r_inst;
                        self.frames.pop();
                        self.pending_res = Some(Ok(r_out));
                    }
                }
                DecodeFrame::Array {
                    r_arr,
                    items,
                    cur_idx,
                    elem_ty,
                    type_args,
                    enclosing_pkg,
                } => {
                    if let Some(item) = items.next() {
                        *cur_idx += 1;
                        self.pending_task = Some(DecodeTask {
                            node: item,
                            ty: elem_ty.clone(),
                            type_args: type_args.clone(),
                            enclosing_pkg: *enclosing_pkg,
                            skip_top_custom_hook: false,
                        });
                    } else {
                        let r_out = *r_arr;
                        self.frames.pop();
                        self.pending_res = Some(Ok(r_out));
                    }
                }
                DecodeFrame::Map {
                    r_map,
                    entries,
                    cur_key_str,
                    cur_r_key,
                    key_ty,
                    val_ty,
                    type_args,
                    enclosing_pkg,
                } => {
                    if let Some((k, v)) = entries.next() {
                        let borrowed_args: Vec<JsonTy<'_>> =
                            type_args.iter().map(OwnedJsonTy::as_borrowed).collect();
                        let kv = match unsafe {
                            parse_json_map_key(w, &k, key_ty.as_borrowed(), &borrowed_args)
                        } {
                            Ok(kv) => kv,
                            Err(e) => {
                                self.frames.pop();
                                self.pending_res = Some(Err(DecodeErr::new(e).prepend_key(&k)));
                                continue;
                            }
                        };
                        *cur_r_key = pool.push(w, kv);
                        *cur_key_str = k;
                        self.pending_task = Some(DecodeTask {
                            node: v,
                            ty: val_ty.clone(),
                            type_args: type_args.clone(),
                            enclosing_pkg: *enclosing_pkg,
                            skip_top_custom_hook: false,
                        });
                    } else {
                        let r_out = *r_map;
                        self.frames.pop();
                        self.pending_res = Some(Ok(r_out));
                    }
                }
                DecodeFrame::Tuple {
                    elem_roots,
                    items,
                    elem_tys,
                    cur_idx,
                    type_args,
                    enclosing_pkg,
                } => {
                    if let Some(item) = items.next() {
                        let i = *cur_idx;
                        *cur_idx += 1;
                        self.pending_task = Some(DecodeTask {
                            node: item,
                            ty: elem_tys[i].clone(),
                            type_args: type_args.clone(),
                            enclosing_pkg: *enclosing_pkg,
                            skip_top_custom_hook: false,
                        });
                    } else {
                        let elems: Vec<Value> =
                            elem_roots.iter().map(|&r| pool.get(w, r)).collect();
                        let tup = w.alloc_tuple_val(&elems);
                        let r_tup = pool.push(w, tup);
                        self.frames.pop();
                        self.pending_res = Some(Ok(r_tup));
                    }
                }
                DecodeFrame::Union {
                    node,
                    members,
                    next_idx,
                    last_err,
                    type_args,
                    enclosing_pkg,
                } => {
                    if *next_idx >= members.len() {
                        let msg = format!("value did not match any union variant ({last_err})");
                        self.frames.pop();
                        self.pending_res = Some(Err(DecodeErr::new(msg)));
                    } else {
                        let m = members[*next_idx].clone();
                        *next_idx += 1;
                        self.pending_task = Some(DecodeTask {
                            node: node.clone(),
                            ty: m,
                            type_args: type_args.clone(),
                            enclosing_pkg: *enclosing_pkg,
                            skip_top_custom_hook: false,
                        });
                    }
                }
                DecodeFrame::AfterFromJsonHook | DecodeFrame::FormatHookException(_) => {
                    unreachable!()
                }
            }
        }
    }

    fn start_task(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        task: DecodeTask,
    ) -> Option<HookCall> {
        let DecodeTask {
            node,
            ty,
            type_args,
            enclosing_pkg,
            skip_top_custom_hook,
        } = task;

        // Resolve `TypeArgRef` before fast-path or container dispatch.
        let eff_ty = match ty {
            OwnedJsonTy::Template(TyTemplate::TypeArgRef(idx)) => type_args
                .get(idx as usize)
                .cloned()
                .unwrap_or(OwnedJsonTy::Dynamic),
            other => other,
        };

        // Delegate all primitives, enums, literals, and non-hooked subtrees to `parse_serde_json_depth_fast`.
        let borrowed_args: Vec<JsonTy<'_>> =
            type_args.iter().map(OwnedJsonTy::as_borrowed).collect();
        match unsafe {
            parse_serde_json_depth_fast(
                w,
                &node,
                eff_ty.as_borrowed(),
                &borrowed_args,
                self.frames.len(),
                skip_top_custom_hook,
            )
        } {
            Ok(v) => {
                self.pending_res = Some(Ok(pool.push(w, v)));
                return None;
            }
            Err(FastDecodeErr::Decode(e)) => {
                self.pending_res = Some(Err(e));
                return None;
            }
            Err(FastDecodeErr::NeedsResumable) => {}
        }

        // Only compound/hooked types (Class, List, Map, Tuple, Union, TypeAlias) can return `NeedsResumable`.
        match eff_ty {
            OwnedJsonTy::Realized(RealizedTy::Class(head, args)) => {
                let class = unsafe { head.declaration().cast::<ClassObject>() };
                let child_args = args.into_iter().map(OwnedJsonTy::Realized).collect();
                self.start_class(w, pool, node, class, child_args, skip_top_custom_hook)
            }
            OwnedJsonTy::Template(TyTemplate::Class(head, args)) => {
                let class = unsafe { head.declaration().cast::<ClassObject>() };
                let child_args: Vec<OwnedJsonTy> = args
                    .into_iter()
                    .map(|a| match a {
                        TyTemplate::TypeArgRef(idx) => type_args
                            .get(idx as usize)
                            .cloned()
                            .unwrap_or(OwnedJsonTy::Dynamic),
                        other => OwnedJsonTy::Template(other),
                    })
                    .collect();
                self.start_class(w, pool, node, class, child_args, skip_top_custom_hook)
            }
            OwnedJsonTy::Realized(RealizedTy::TypeAlias(head))
            | OwnedJsonTy::Template(TyTemplate::TypeAlias(head)) => {
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                self.pending_task = Some(DecodeTask {
                    node,
                    ty: OwnedJsonTy::Realized(alias.definition.clone()),
                    type_args: Vec::new(),
                    enclosing_pkg,
                    skip_top_custom_hook,
                });
                None
            }
            OwnedJsonTy::Realized(RealizedTy::List(elem)) => {
                self.start_array(
                    w,
                    pool,
                    node,
                    OwnedJsonTy::Realized(*elem),
                    type_args,
                    enclosing_pkg,
                );
                None
            }
            OwnedJsonTy::Template(TyTemplate::List(elem)) => {
                self.start_array(
                    w,
                    pool,
                    node,
                    OwnedJsonTy::Template(*elem),
                    type_args,
                    enclosing_pkg,
                );
                None
            }
            OwnedJsonTy::Realized(RealizedTy::Map { key, value }) => {
                self.start_map(
                    w,
                    pool,
                    node,
                    OwnedJsonTy::Realized(*key),
                    OwnedJsonTy::Realized(*value),
                    type_args,
                    enclosing_pkg,
                );
                None
            }
            OwnedJsonTy::Template(TyTemplate::Map { key, value }) => {
                self.start_map(
                    w,
                    pool,
                    node,
                    OwnedJsonTy::Template(*key),
                    OwnedJsonTy::Template(*value),
                    type_args,
                    enclosing_pkg,
                );
                None
            }
            OwnedJsonTy::Realized(RealizedTy::Tuple(elems)) => {
                let elem_tys = elems.into_iter().map(OwnedJsonTy::Realized).collect();
                self.start_tuple(node, elem_tys, type_args, enclosing_pkg);
                None
            }
            OwnedJsonTy::Template(TyTemplate::Tuple(elems)) => {
                let elem_tys = elems.into_iter().map(OwnedJsonTy::Template).collect();
                self.start_tuple(node, elem_tys, type_args, enclosing_pkg);
                None
            }
            OwnedJsonTy::Realized(RealizedTy::Union(members)) => {
                let ms = members.into_iter().map(OwnedJsonTy::Realized).collect();
                self.start_union(node, ms, type_args, enclosing_pkg);
                None
            }
            OwnedJsonTy::Template(TyTemplate::Union(members)) => {
                let ms = members.into_iter().map(OwnedJsonTy::Template).collect();
                self.start_union(node, ms, type_args, enclosing_pkg);
                None
            }
            _ => unreachable!("parse_serde_json_depth_fast handles all leaf/unsupported types"),
        }
    }

    fn start_class(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        node: serde_json::Value,
        class: ThinPtr<ClassObject>,
        child_type_args: Vec<OwnedJsonTy>,
        skip_top_custom_hook: bool,
    ) -> Option<HookCall> {
        let cls_ref = unsafe { class.as_ref() };
        if !skip_top_custom_hook
            && let Some(from_json_fn) =
                unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_FROM_JSON) }
        {
            let json_val = json_node_to_dynamic_value(w, &node);
            let r_json = pool.push(w, json_val);
            self.frames.push(DecodeFrame::AfterFromJsonHook);
            return Some(HookCall::one_arg(from_json_fn.cast::<c_void>(), r_json));
        }
        let serde_json::Value::Object(obj_map) = node else {
            unreachable!("parse_serde_json_depth_fast validated non-RUST class object shape");
        };
        let inst = unsafe { w.alloc_instance_val(class) };
        let r_inst = pool.push(w, inst);
        self.frames.push(DecodeFrame::Class {
            class,
            r_inst,
            obj_map,
            field_idx: 0,
            cur_field_slot: 0,
            cur_lookup_name: String::new(),
            child_type_args,
            enclosing_pkg: *cls_ref.package(),
        });
        None
    }

    fn start_array(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        node: serde_json::Value,
        elem_ty: OwnedJsonTy,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    ) {
        let serde_json::Value::Array(items) = node else {
            unreachable!("parse_serde_json_depth_fast validated JSON array");
        };
        let arr = w.alloc_array_val(items.len(), None);
        self.frames.push(DecodeFrame::Array {
            r_arr: pool.push(w, arr),
            items: items.into_iter(),
            cur_idx: 0,
            elem_ty,
            type_args,
            enclosing_pkg,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn start_map(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        node: serde_json::Value,
        key_ty: OwnedJsonTy,
        val_ty: OwnedJsonTy,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    ) {
        let serde_json::Value::Object(entries) = node else {
            unreachable!("parse_serde_json_depth_fast validated JSON object for map");
        };
        let map = w.alloc_map_val(entries.len(), None, None);
        self.frames.push(DecodeFrame::Map {
            r_map: pool.push(w, map),
            entries: entries.into_iter(),
            cur_key_str: String::new(),
            cur_r_key: 0,
            key_ty,
            val_ty,
            type_args,
            enclosing_pkg,
        });
    }

    fn start_tuple(
        &mut self,
        node: serde_json::Value,
        elem_tys: Vec<OwnedJsonTy>,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    ) {
        let serde_json::Value::Array(items) = node else {
            unreachable!("parse_serde_json_depth_fast validated JSON array for tuple");
        };
        self.frames.push(DecodeFrame::Tuple {
            elem_roots: Vec::with_capacity(elem_tys.len()),
            items: items.into_iter(),
            elem_tys,
            cur_idx: 0,
            type_args,
            enclosing_pkg,
        });
    }

    fn start_union(
        &mut self,
        node: serde_json::Value,
        members: Vec<OwnedJsonTy>,
        type_args: Vec<OwnedJsonTy>,
        enclosing_pkg: Option<ThinPtr<PackageObject>>,
    ) {
        let borrowed_args: Vec<JsonTy<'_>> =
            type_args.iter().map(OwnedJsonTy::as_borrowed).collect();
        let non_null: Vec<OwnedJsonTy> = members
            .iter()
            .filter(|m| !ty_is_null(m.as_borrowed(), &borrowed_args))
            .cloned()
            .collect();
        if non_null.len() == 1 && non_null.len() < members.len() {
            self.pending_task = Some(DecodeTask {
                node,
                ty: non_null.into_iter().next().unwrap(),
                type_args,
                enclosing_pkg,
                skip_top_custom_hook: false,
            });
            return;
        }
        self.frames.push(DecodeFrame::Union {
            node,
            members,
            next_idx: 0,
            last_err: String::new(),
            type_args,
            enclosing_pkg,
        });
    }
}

// ============================================================================
// Driver: JsonStringifyDriver (`baml.json.stringify` / `stringify_structural`)
// ============================================================================

struct StringifyTask {
    r_val: usize,
    ty: OwnedJsonTy,
    skip_top_custom_hook: bool,
}

enum StringifyFrame {
    Array {
        r_arr: usize,
        idx: usize,
        elem_ty: OwnedJsonTy,
        out: Vec<serde_json::Value>,
    },
    Tuple {
        r_tup: usize,
        idx: usize,
        len: usize,
        elem_tys: Vec<OwnedJsonTy>,
        out: Vec<serde_json::Value>,
    },
    Map {
        entries: Vec<(usize, usize)>,
        idx: usize,
        val_ty: OwnedJsonTy,
        cur_key: String,
        cur_r_val: Option<usize>,
        key_fmt: Option<FormatDriver>,
        out: serde_json::Map<String, serde_json::Value>,
    },
    Instance {
        r_inst: usize,
        class: ThinPtr<ClassObject>,
        field_idx: usize,
        cur_key: String,
        out: serde_json::Map<String, serde_json::Value>,
    },
    AfterToJsonHook,
    FormatHookException(HookExceptionFormatter),
}

struct JsonStringifyDriver {
    frames: Vec<StringifyFrame>,
    pending_task: Option<StringifyTask>,
    pending_res: Option<Result<serde_json::Value, SerializeErr>>,
}

impl JsonStringifyDriver {
    fn new(r_val: usize, ty: OwnedJsonTy, skip_top_custom_hook: bool) -> Self {
        Self {
            frames: Vec::new(),
            pending_task: Some(StringifyTask {
                r_val,
                ty,
                skip_top_custom_hook,
            }),
            pending_res: None,
        }
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        if let Some(ret) = hook_ret {
            match self.frames.last_mut() {
                Some(StringifyFrame::AfterToJsonHook) => {
                    self.frames.pop();
                    if let Some((exc, ctx)) = w.take_exception() {
                        match HookExceptionFormatter::start_caught(
                            w,
                            pool,
                            exc,
                            ctx,
                            "to_json threw an exception",
                        ) {
                            HookFormatStart::Cancelled => return DriverStep::Done(Value::NULL),
                            HookFormatStart::Ready(msg) => {
                                self.pending_res =
                                    Some(Err(SerializeErr::new("unserializable", msg)));
                            }
                            HookFormatStart::NeedCall(c, fmt) => {
                                self.frames.push(StringifyFrame::FormatHookException(fmt));
                                return DriverStep::Call(c);
                            }
                        }
                    } else {
                        self.pending_task = Some(StringifyTask {
                            r_val: pool.push(w, ret),
                            ty: OwnedJsonTy::Dynamic,
                            skip_top_custom_hook: false,
                        });
                    }
                }
                Some(StringifyFrame::FormatHookException(fmt)) => match fmt.resume(w, pool, ret) {
                    HookFormatResume::Cancelled => return DriverStep::Done(Value::NULL),
                    HookFormatResume::NeedCall(c) => return DriverStep::Call(c),
                    HookFormatResume::Ready(msg) => {
                        self.frames.pop();
                        self.pending_res = Some(Err(SerializeErr::new("unserializable", msg)));
                    }
                },
                Some(StringifyFrame::Map {
                    key_fmt,
                    cur_key,
                    cur_r_val,
                    val_ty,
                    ..
                }) if key_fmt.is_some() => {
                    if let Some((exc, ctx)) = w.take_exception() {
                        if is_cancelled_exception(w, exc) {
                            w.rethrow_exception(exc, ctx);
                            return DriverStep::Done(Value::NULL);
                        }
                        self.frames.pop();
                        self.pending_res = Some(Err(SerializeErr::new(
                            "map_key",
                            "map key formatting threw an exception",
                        )));
                    } else {
                        let fsub = key_fmt.as_mut().unwrap();
                        match fsub.step(w, pool, Some(ret)) {
                            DriverStep::Call(c) => return DriverStep::Call(c),
                            DriverStep::Done(k_str) => {
                                *key_fmt = None;
                                *cur_key = k_str;
                                self.pending_task = Some(StringifyTask {
                                    r_val: cur_r_val.take().unwrap(),
                                    ty: val_ty.clone(),
                                    skip_top_custom_hook: false,
                                });
                            }
                        }
                    }
                }
                _ => return DriverStep::Done(Value::NULL),
            }
        }

        loop {
            if let Some(res) = self.pending_res.take() {
                let Some(top) = self.frames.last_mut() else {
                    return match res {
                        Ok(jv) => match serde_json::to_string(&jv) {
                            Ok(s) => DriverStep::Done(w.alloc_string_val(&s)),
                            Err(e) => {
                                let err = SerializeErr::new(
                                    "unserializable",
                                    format!("JSON serialization error: {e}"),
                                );
                                throw_json_serialization_error(w, &err);
                                DriverStep::Done(Value::NULL)
                            }
                        },
                        Err(err) => {
                            throw_json_serialization_error(w, &err);
                            DriverStep::Done(Value::NULL)
                        }
                    };
                };
                match (top, res) {
                    (StringifyFrame::Array { out, .. }, Ok(jv)) => out.push(jv),
                    (StringifyFrame::Array { idx, .. }, Err(e)) => {
                        let i = idx.saturating_sub(1);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_index(i)));
                        continue;
                    }
                    (StringifyFrame::Tuple { out, .. }, Ok(jv)) => out.push(jv),
                    (StringifyFrame::Tuple { idx, .. }, Err(e)) => {
                        let i = idx.saturating_sub(1);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_index(i)));
                        continue;
                    }
                    (StringifyFrame::Map { cur_key, out, .. }, Ok(jv)) => {
                        out.insert(std::mem::take(cur_key), jv);
                    }
                    (StringifyFrame::Map { cur_key, .. }, Err(e)) => {
                        let k = std::mem::take(cur_key);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_key(&k)));
                        continue;
                    }
                    (StringifyFrame::Instance { cur_key, out, .. }, Ok(jv)) => {
                        out.insert(std::mem::take(cur_key), jv);
                    }
                    (StringifyFrame::Instance { cur_key, .. }, Err(e)) => {
                        let k = std::mem::take(cur_key);
                        self.frames.pop();
                        self.pending_res = Some(Err(e.prepend_field(&k)));
                        continue;
                    }
                    (
                        StringifyFrame::AfterToJsonHook | StringifyFrame::FormatHookException(_),
                        _,
                    ) => {
                        unreachable!()
                    }
                }
            }

            if let Some(task) = self.pending_task.take() {
                let val = pool.get(w, task.r_val);
                // Delegate all leaves and non-hooked subtrees to `value_to_serde_json_depth_fast`.
                match unsafe {
                    value_to_serde_json_depth_fast(
                        w,
                        val,
                        task.ty.as_borrowed(),
                        self.frames.len(),
                        task.skip_top_custom_hook,
                    )
                } {
                    Ok(jv) => {
                        self.pending_res = Some(Ok(jv));
                        continue;
                    }
                    Err(FastSerializeErr::Serialize(e)) => {
                        self.pending_res = Some(Err(e));
                        continue;
                    }
                    Err(FastSerializeErr::NeedsResumable) => {}
                }

                // Only Cell / Array / Tuple / Map / Instance can return `NeedsResumable`.
                let val = pool.get(w, task.r_val);
                let eff_ty = task.ty.unwrap_nullable();
                match unsafe { value_layout(val) } {
                    Some(ObjectLayout::Cell) => {
                        let inner = unsafe {
                            (*value_as_raw_ptr(val).cast::<CellObject>())
                                .value
                                .get_relaxed()
                        };
                        self.pending_task = Some(StringifyTask {
                            r_val: pool.push(w, inner),
                            ty: eff_ty,
                            skip_top_custom_hook: task.skip_top_custom_hook,
                        });
                    }
                    Some(ObjectLayout::Array) => {
                        let elem_ty = match eff_ty {
                            OwnedJsonTy::Realized(RealizedTy::List(e)) => OwnedJsonTy::Realized(*e),
                            OwnedJsonTy::Template(TyTemplate::List(e)) => OwnedJsonTy::Template(*e),
                            _ => OwnedJsonTy::Dynamic,
                        };
                        self.frames.push(StringifyFrame::Array {
                            r_arr: task.r_val,
                            idx: 0,
                            elem_ty,
                            out: Vec::new(),
                        });
                    }
                    Some(ObjectLayout::Tuple) => {
                        let tup = unsafe {
                            ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(val).cast(),
                            ))
                        };
                        let len = unsafe { *tup.as_ref().len() } as usize;
                        let elem_tys = match eff_ty {
                            OwnedJsonTy::Realized(RealizedTy::Tuple(es)) => {
                                es.into_iter().map(OwnedJsonTy::Realized).collect()
                            }
                            OwnedJsonTy::Template(TyTemplate::Tuple(es)) => {
                                es.into_iter().map(OwnedJsonTy::Template).collect()
                            }
                            _ => Vec::new(),
                        };
                        self.frames.push(StringifyFrame::Tuple {
                            r_tup: task.r_val,
                            idx: 0,
                            len,
                            elem_tys,
                            out: Vec::with_capacity(len),
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        let val_ty = match eff_ty {
                            OwnedJsonTy::Realized(RealizedTy::Map { value, .. }) => {
                                OwnedJsonTy::Realized(*value)
                            }
                            OwnedJsonTy::Template(TyTemplate::Map { value, .. }) => {
                                OwnedJsonTy::Template(*value)
                            }
                            _ => OwnedJsonTy::Dynamic,
                        };
                        let entries = pool.push_map_entries_snapshot(w, val);
                        self.frames.push(StringifyFrame::Map {
                            entries,
                            idx: 0,
                            val_ty,
                            cur_key: String::new(),
                            cur_r_val: None,
                            key_fmt: None,
                            out: serde_json::Map::new(),
                        });
                    }
                    Some(ObjectLayout::Instance) => {
                        let inst = unsafe {
                            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(val).cast(),
                            ))
                        };
                        let class = unsafe { *inst.as_ref().class() };
                        let cls_ref = unsafe { class.as_ref() };
                        if !task.skip_top_custom_hook
                            && let Some(to_json_fn) =
                                unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_TO_JSON) }
                        {
                            self.frames.push(StringifyFrame::AfterToJsonHook);
                            return DriverStep::Call(HookCall::one_arg(
                                to_json_fn.cast::<c_void>(),
                                task.r_val,
                            ));
                        }
                        self.frames.push(StringifyFrame::Instance {
                            r_inst: task.r_val,
                            class,
                            field_idx: 0,
                            cur_key: String::new(),
                            out: serde_json::Map::new(),
                        });
                    }
                    _ => unreachable!("value_to_serde_json_depth_fast handles all other layouts"),
                }
                continue;
            }

            let Some(top) = self.frames.last_mut() else {
                return DriverStep::Done(Value::NULL);
            };
            match top {
                StringifyFrame::Array {
                    r_arr,
                    idx,
                    elem_ty,
                    out,
                } => {
                    let cur_arr = value_as_raw_ptr(pool.get(w, *r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if *idx >= cur_len {
                        let arr = serde_json::Value::Array(std::mem::take(out));
                        self.frames.pop();
                        self.pending_res = Some(Ok(arr));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let data =
                            unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                        let elem = unsafe { (*data.add(i)).get_relaxed() };
                        self.pending_task = Some(StringifyTask {
                            r_val: pool.push(w, elem),
                            ty: elem_ty.clone(),
                            skip_top_custom_hook: false,
                        });
                    }
                }
                StringifyFrame::Tuple {
                    r_tup,
                    idx,
                    len,
                    elem_tys,
                    out,
                } => {
                    if *idx >= *len {
                        let arr = serde_json::Value::Array(std::mem::take(out));
                        self.frames.pop();
                        self.pending_res = Some(Ok(arr));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_tup));
                        let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                        let et = elem_tys.get(i).cloned().unwrap_or(OwnedJsonTy::Dynamic);
                        self.pending_task = Some(StringifyTask {
                            r_val: pool.push(w, elem),
                            ty: et,
                            skip_top_custom_hook: false,
                        });
                    }
                }
                StringifyFrame::Map {
                    entries,
                    idx,
                    val_ty,
                    cur_key,
                    cur_r_val,
                    key_fmt,
                    out,
                } => {
                    if *idx >= entries.len() {
                        let obj = serde_json::Value::Object(std::mem::take(out));
                        self.frames.pop();
                        self.pending_res = Some(Ok(obj));
                    } else {
                        let (r_ek, r_ev) = entries[*idx];
                        *idx += 1;
                        let ek_now = pool.get(w, r_ek);
                        if unsafe { value_layout(ek_now) } == Some(ObjectLayout::EnumVariant) {
                            let ev_obj =
                                unsafe { &*value_as_raw_ptr(ek_now).cast::<EnumVariantObject>() };
                            *cur_key = ev_obj
                                .attrs
                                .json_rename
                                .as_deref()
                                .or(ev_obj.attrs.alias.as_deref())
                                .unwrap_or(&ev_obj.name)
                                .to_string();
                            self.pending_task = Some(StringifyTask {
                                r_val: r_ev,
                                ty: val_ty.clone(),
                                skip_top_custom_hook: false,
                            });
                        } else {
                            match unsafe { format_value_fast(w, ek_now, false) } {
                                Ok(s) => {
                                    *cur_key = s;
                                    self.pending_task = Some(StringifyTask {
                                        r_val: r_ev,
                                        ty: val_ty.clone(),
                                        skip_top_custom_hook: false,
                                    });
                                }
                                Err(NeedsResumable) => {
                                    let mut fsub = FormatDriver::new(r_ek, false);
                                    match fsub.step(w, pool, None) {
                                        DriverStep::Call(c) => {
                                            *cur_r_val = Some(r_ev);
                                            *key_fmt = Some(fsub);
                                            return DriverStep::Call(c);
                                        }
                                        DriverStep::Done(s) => {
                                            *cur_key = s;
                                            self.pending_task = Some(StringifyTask {
                                                r_val: r_ev,
                                                ty: val_ty.clone(),
                                                skip_top_custom_hook: false,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                StringifyFrame::Instance {
                    r_inst,
                    class,
                    field_idx,
                    cur_key,
                    out,
                } => {
                    let cls_ref = unsafe { class.as_ref() };
                    let fields = cls_ref.fields();
                    let type_args = usize::from(*cls_ref.type_args());
                    let mut queued = false;
                    while *field_idx < fields.len() {
                        let i = *field_idx;
                        *field_idx += 1;
                        let field = &fields[i];
                        if field.attrs.skip {
                            continue;
                        }
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                        let fv = unsafe {
                            (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed()
                        };
                        if field.attrs.json_omit_null && fv.is_null() {
                            continue;
                        }
                        let key: &str = field
                            .attrs
                            .json_rename
                            .as_deref()
                            .or(field.attrs.alias.as_deref())
                            .unwrap_or(&field.name);
                        *cur_key = key.to_string();
                        self.pending_task = Some(StringifyTask {
                            r_val: pool.push(w, fv),
                            ty: OwnedJsonTy::Template(field.ty.clone()),
                            skip_top_custom_hook: false,
                        });
                        queued = true;
                        break;
                    }
                    if !queued {
                        let obj = serde_json::Value::Object(std::mem::take(out));
                        self.frames.pop();
                        self.pending_res = Some(Ok(obj));
                    }
                }
                StringifyFrame::AfterToJsonHook | StringifyFrame::FormatHookException(_) => {
                    unreachable!()
                }
            }
        }
    }
}

// ============================================================================
// Top-Level DriverState Enum & `baml_rt_driver_resume`
// ============================================================================

enum DriverState {
    Eq(EqDriver),
    Format(FormatOpDriver),
    MapOp(MapOpDriver),
    Compare(CompareDriver),
    HashStructural(HashStructuralDriver),
    JsonDecode(JsonDecodeDriver),
    JsonStringify(JsonStringifyDriver),
}

impl DriverState {
    #[inline]
    fn handles_exception(&self) -> bool {
        matches!(
            self,
            Self::JsonDecode(_)
                | Self::JsonStringify(_)
                | Self::MapOp(MapOpDriver {
                    phase: MapOpPhase::FormatMissingKey(_),
                    ..
                })
        )
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        match self {
            Self::Eq(d) => match d.step(w, pool, hook_ret) {
                DriverStep::Done(eq) => DriverStep::Done(Value::boolean(eq)),
                DriverStep::Call(c) => DriverStep::Call(c),
            },
            Self::Format(d) => d.step(w, pool, hook_ret),
            Self::MapOp(d) => d.step(w, pool, hook_ret),
            Self::Compare(d) => d.step(w, pool, hook_ret),
            Self::HashStructural(d) => d.step(w, pool, hook_ret),
            Self::JsonDecode(d) => d.step(w, pool, hook_ret),
            Self::JsonStringify(d) => d.step(w, pool, hook_ret),
        }
    }
}

/// Runs the first step of a newly constructed [`DriverState`], allocating the
/// `RustInstanceObject` wrapper ONLY if it actually yields a [`HookCall`].
fn start_driver(
    w: &mut OSWorker,
    pool: &RootPool,
    mark: usize,
    mut driver: DriverState,
    step: &mut HookStepOut,
) -> u8 {
    let status = match driver.step(w, pool, None) {
        DriverStep::Done(res) => step.write_done(res),
        DriverStep::Call(call) => {
            // Allocate `state_val` BEFORE reading `args`/`type_args_arr` from `pool`
            // so Cheney GC during `alloc_driver_state` cannot stale any `Value` in `step`!
            let state_val = alloc_driver_state(w, driver);
            let args = [
                call.arg_roots[0].map_or(Value::NULL, |r| pool.get(w, r)),
                call.arg_roots[1].map_or(Value::NULL, |r| pool.get(w, r)),
            ];
            let ta_arr = call.type_args_root.map_or(Value::NULL, |r| pool.get(w, r));
            step.write_call(
                state_val,
                pool.value(w),
                call.fn_ptr,
                args,
                call.argc,
                ta_arr,
                call.ntypeargs,
            )
        }
    };
    w.pop_roots_to(mark);
    status
}

fn start_with_1_root(
    w: &mut OSWorker,
    val: Value,
    build: impl FnOnce(usize) -> DriverState,
    step: &mut HookStepOut,
) -> u8 {
    let mark = w.root_mark();
    let t_v = w.push_root(val);
    let pool = RootPool::new(w);
    let r_v = pool.push(w, w.get_root(t_v));
    start_driver(w, &pool, mark, build(r_v), step)
}

fn start_with_2_roots(
    w: &mut OSWorker,
    a: Value,
    b: Value,
    build: impl FnOnce(usize, usize) -> DriverState,
    step: &mut HookStepOut,
) -> u8 {
    let mark = w.root_mark();
    let t_a = w.push_root(a);
    let t_b = w.push_root(b);
    let pool = RootPool::new(w);
    let r_a = pool.push(w, w.get_root(t_a));
    let r_b = pool.push(w, w.get_root(t_b));
    start_driver(w, &pool, mark, build(r_a, r_b), step)
}

/// Initializes a caller-allocated (potentially uninitialized) `HookStepOut`
/// stack slot before forming `&mut HookStepOut`.
#[inline]
unsafe fn init_step_out<'a>(step: *mut HookStepOut) -> &'a mut HookStepOut {
    unsafe {
        step.write(HookStepOut::ZERO);
        &mut *step
    }
}

/// Shared C-ABI resume entrypoint invoked by compiled `emit_resumable_op_loop`
/// (and `cli_entry::run_driver_in_cli`) after each `HOOK_STEP_CALL` returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_driver_resume(
    worker: *mut OSWorker,
    state_hdr: usize,
    state_pay: usize,
    roots_hdr: usize,
    roots_pay: usize,
    ret_hdr: usize,
    ret_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let state_val = value_from_parts(state_hdr, state_pay);
    let roots_val = value_from_parts(roots_hdr, roots_pay);
    let hook_ret = value_from_parts(ret_hdr, ret_pay);

    let mark = w.root_mark();
    let r_state = w.push_root(state_val);
    let pool = RootPool::from_existing(w, roots_val);
    let r_ret = w.push_root(hook_ret);

    let Some(slot) = (unsafe { take_driver_slot(w.get_root(r_state)) }) else {
        w.pop_roots_to(mark);
        return step.write_done(Value::NULL);
    };
    let Some(mut driver) = slot.take() else {
        w.pop_roots_to(mark);
        return step.write_done(Value::NULL);
    };

    if w.has_exception() && !driver.handles_exception() {
        drop(driver);
        w.pop_roots_to(mark);
        return step.write_done(Value::NULL);
    }

    let cur_ret = w.get_root(r_ret);
    let status = match driver.step(w, &pool, Some(cur_ret)) {
        DriverStep::Done(res) => {
            drop(driver);
            step.write_done(res)
        }
        DriverStep::Call(call) => {
            if let Some(slot_after) = unsafe { take_driver_slot(w.get_root(r_state)) } {
                *slot_after = Some(driver);
            }
            let args = [
                call.arg_roots[0].map_or(Value::NULL, |r| pool.get(w, r)),
                call.arg_roots[1].map_or(Value::NULL, |r| pool.get(w, r)),
            ];
            let ta_arr = call.type_args_root.map_or(Value::NULL, |r| pool.get(w, r));
            step.write_call(
                w.get_root(r_state),
                pool.value(w),
                call.fn_ptr,
                args,
                call.argc,
                ta_arr,
                call.ntypeargs,
            )
        }
    };
    w.pop_roots_to(mark);
    status
}

// ============================================================================
// Resumable C-ABI `baml_rt_*_start` Entrypoints
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_eq_start(
    worker: *mut OSWorker,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let r_lhs = w.push_root(value_from_parts(lhs_hdr, lhs_pay));
    let r_rhs = w.push_root(value_from_parts(rhs_hdr, rhs_pay));
    if let Ok(eq) = unsafe { value_eq_fast(w, w.get_root(r_lhs), w.get_root(r_rhs)) } {
        w.pop_roots_to(mark);
        return step.write_done(Value::boolean(eq));
    }
    let lhs = w.get_root(r_lhs);
    let rhs = w.get_root(r_rhs);
    w.pop_roots_to(mark);
    // Single-step tail call when top-level `(lhs, rhs)` is a class with `$hook.eq`!
    if unsafe { value_layout(lhs) } == Some(ObjectLayout::Instance)
        && unsafe { value_layout(rhs) } == Some(ObjectLayout::Instance)
    {
        let la = unsafe {
            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                value_as_raw_ptr(lhs).cast(),
            ))
        };
        let rb = unsafe {
            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                value_as_raw_ptr(rhs).cast(),
            ))
        };
        let ca = unsafe { *la.as_ref().class() };
        let cb = unsafe { *rb.as_ref().class() };
        if ca == cb
            && let Some(eq_fn) = unsafe { lookup_class_hook_ptr(ca.as_ref(), CLASS_HOOK_EQ) }
        {
            return step.write_tail_call(eq_fn.cast::<c_void>(), [lhs, rhs], 2, Value::NULL, 0);
        }
    }
    start_with_2_roots(
        w,
        lhs,
        rhs,
        |rl, rr| DriverState::Eq(EqDriver::new(rl, rr)),
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_to_string_start(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    if let Ok(s) = unsafe { format_value_fast(w, val, false) } {
        return step.write_done(w.alloc_string_val(&s));
    }
    // Single-step tail call when top-level `val` has `$hook.to_string`!
    if unsafe { value_layout(val) } == Some(ObjectLayout::Instance) {
        let inst = unsafe {
            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                value_as_raw_ptr(val).cast(),
            ))
        };
        let cls_ref = unsafe { inst.as_ref().class().as_ref() };
        if let Some(to_str_fn) = unsafe { lookup_class_hook_ptr(cls_ref, CLASS_HOOK_TO_STRING) } {
            return step.write_tail_call(
                to_str_fn.cast::<c_void>(),
                [val, Value::NULL],
                1,
                Value::NULL,
                0,
            );
        }
    }
    start_with_1_root(
        w,
        val,
        |r_v| {
            DriverState::Format(FormatOpDriver {
                sub: Some(FormatDriver::new(r_v, false)),
                mode: FormatDriverMode::ReturnString,
            })
        },
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_to_string_default_start(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    if let Ok(s) = unsafe { format_value_fast(w, val, true) } {
        return step.write_done(w.alloc_string_val(&s));
    }
    start_with_1_root(
        w,
        val,
        |r_v| {
            DriverState::Format(FormatOpDriver {
                sub: Some(FormatDriver::new(r_v, true)),
                mode: FormatDriverMode::ReturnString,
            })
        },
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_error_context_to_string_start(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    const CHAIN_SEP: &str = "\n\nDuring handling of the above error, another error occurred:\n\n";
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let mut links: Vec<(usize, usize)> = Vec::new();
    let mut cur = value_from_parts(hdr, pay);
    while !cur.is_null() && links.len() < MAX_RECURSION_DEPTH {
        let Some(err) = (unsafe { read_inst_slot(cur, 0) }) else {
            break;
        };
        let trace = unsafe { read_inst_slot(cur, 1) }.unwrap_or(Value::NULL);
        let cause = unsafe { read_inst_slot(cur, 2) }.unwrap_or(Value::NULL);
        links.push((w.push_root(err), w.push_root(trace)));
        cur = cause;
    }

    let mut text = String::new();
    let mut needs_resumable = false;
    for (i, &(r_err, r_trace)) in links.iter().rev().enumerate() {
        if i > 0 {
            text.push_str(CHAIN_SEP);
        }
        let trace_str = unsafe { format_stack_trace_value(w.get_root(r_trace)) };
        let _ = write!(text, "{trace_str}");
        let err_val = w.get_root(r_err);
        let err_str = if let Some(s) = unsafe { read_str(err_val) } {
            s.to_string()
        } else {
            match unsafe { format_value_fast(w, err_val, true) } {
                Ok(s) => s,
                Err(NeedsResumable) => {
                    needs_resumable = true;
                    break;
                }
            }
        };
        let _ = write!(text, "\n{err_str}");
    }
    if !needs_resumable {
        w.pop_roots_to(mark);
        let res = w.alloc_string_val(text.trim_end());
        return step.write_done(res);
    }

    let pool = RootPool::new(w);
    let mut driver_links = Vec::with_capacity(links.len());
    for (r_err, r_trace) in links {
        let trace_str = unsafe { format_stack_trace_value(w.get_root(r_trace)) };
        driver_links.push((pool.push(w, w.get_root(r_err)), trace_str));
    }
    let driver = DriverState::Format(FormatOpDriver {
        sub: None,
        mode: FormatDriverMode::ErrorContext {
            links: driver_links,
            first: true,
            acc: String::new(),
        },
    });
    start_driver(w, &pool, mark, driver, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_join_start(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    sep_hdr: usize,
    sep_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let arr = value_from_parts(arr_hdr, arr_pay);
    let sep = value_from_parts(sep_hdr, sep_pay);
    if let Ok(res) = unsafe { array_join_fast(w, arr, sep) } {
        return step.write_done(res);
    }
    let sep_str = unsafe { read_str(sep).unwrap_or("") }.to_string();
    start_with_1_root(
        w,
        arr,
        |r_arr| {
            DriverState::Format(FormatOpDriver {
                sub: None,
                mode: FormatDriverMode::ArrayJoin {
                    r_arr,
                    sep: sep_str,
                    idx: 0,
                    acc: String::new(),
                },
            })
        },
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_eprintln_start(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    if let Ok(s) = unsafe { format_value_fast(w, val, false) } {
        w.in_native(|| {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(s.as_bytes());
            let _ = err.write_all(b"\n");
        });
        return step.write_done(Value::NULL);
    }
    start_with_1_root(
        w,
        val,
        |r_v| {
            DriverState::Format(FormatOpDriver {
                sub: Some(FormatDriver::new(r_v, false)),
                mode: FormatDriverMode::Eprintln,
            })
        },
        step,
    )
}

fn start_map_op_driver(
    w: &mut OSWorker,
    kind: MapOpKind,
    map: Value,
    key: Value,
    val: Value,
    step: &mut HookStepOut,
) -> u8 {
    let mark = w.root_mark();
    let t_m = w.push_root(map);
    let t_k = w.push_root(key);
    let t_v = w.push_root(val);
    let pool = RootPool::new(w);
    let r_map = pool.push(w, w.get_root(t_m));
    let r_key = pool.push(w, w.get_root(t_k));
    let r_val = pool.push(w, w.get_root(t_v));
    let phase = match unsafe { hash_value_fast(w, pool.get(w, r_key)) } {
        Ok(hash) => MapOpPhase::Probe { hash, retries: 0 },
        Err(FastHashErr::NeedsResumable) => MapOpPhase::HashKey(HashDriver::new(r_key)),
        Err(FastHashErr::Unhashable(err)) => {
            w.pop_roots_to(mark);
            return step.write_done(match kind {
                MapOpKind::Has => Value::boolean(false),
                MapOpKind::GetOrNull | MapOpKind::Remove => Value::NULL,
                MapOpKind::Get | MapOpKind::SetReturningPrev | MapOpKind::GetOrInsert => {
                    w.throw_panic(RtPanic::UserPanic(&err));
                    Value::NULL
                }
            });
        }
    };
    let driver = DriverState::MapOp(MapOpDriver {
        kind,
        r_map,
        r_key,
        r_val,
        phase,
    });
    start_driver(w, &pool, mark, driver, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_has_start(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let r_map = w.push_root(value_from_parts(map_hdr, map_pay));
    let r_key = w.push_root(value_from_parts(key_hdr, key_pay));
    if let Ok(found) = unsafe { map_has_fast(w, w.get_root(r_map), w.get_root(r_key)) } {
        w.pop_roots_to(mark);
        return step.write_done(Value::boolean(found));
    }
    let map = w.get_root(r_map);
    let key = w.get_root(r_key);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::Has, map, key, Value::NULL, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_or_null_start(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let r_map = w.push_root(value_from_parts(map_hdr, map_pay));
    let r_key = w.push_root(value_from_parts(key_hdr, key_pay));
    if let Ok(val) = unsafe { map_get_or_null_fast(w, w.get_root(r_map), w.get_root(r_key)) } {
        w.pop_roots_to(mark);
        return step.write_done(val);
    }
    let map = w.get_root(r_map);
    let key = w.get_root(r_key);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::GetOrNull, map, key, Value::NULL, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_start(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let r_map = w.push_root(value_from_parts(map_hdr, map_pay));
    let r_key = w.push_root(value_from_parts(key_hdr, key_pay));
    if let Ok(val) = unsafe { map_get_fast(w, w.get_root(r_map), w.get_root(r_key)) } {
        w.pop_roots_to(mark);
        return step.write_done(val);
    }
    let map = w.get_root(r_map);
    let key = w.get_root(r_key);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::Get, map, key, Value::NULL, step)
}

/// Single-lookup `Map.set` returning the previous value (or `NULL` if absent) (`NB-34`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_set_start(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    val_hdr: usize,
    val_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let r_map = w.push_root(value_from_parts(map_hdr, map_pay));
    let r_key = w.push_root(value_from_parts(key_hdr, key_pay));
    let r_val = w.push_root(value_from_parts(val_hdr, val_pay));
    if let Ok(prev) =
        unsafe { map_set_fast(w, w.get_root(r_map), w.get_root(r_key), w.get_root(r_val)) }
    {
        w.pop_roots_to(mark);
        return step.write_done(prev);
    }
    let map = w.get_root(r_map);
    let key = w.get_root(r_key);
    let val = w.get_root(r_val);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::SetReturningPrev, map, key, val, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_remove_start(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let r_map = w.push_root(value_from_parts(map_hdr, map_pay));
    let r_key = w.push_root(value_from_parts(key_hdr, key_pay));
    if let Ok(removed) = unsafe { map_remove_fast(w, w.get_root(r_map), w.get_root(r_key)) } {
        w.pop_roots_to(mark);
        return step.write_done(removed);
    }
    let map = w.get_root(r_map);
    let key = w.get_root(r_key);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::Remove, map, key, Value::NULL, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_or_insert_start(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    def_hdr: usize,
    def_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let mark = w.root_mark();
    let r_map = w.push_root(value_from_parts(map_hdr, map_pay));
    let r_key = w.push_root(value_from_parts(key_hdr, key_pay));
    let r_def = w.push_root(value_from_parts(def_hdr, def_pay));
    if let Ok(val) = unsafe {
        map_get_or_insert_fast(w, w.get_root(r_map), w.get_root(r_key), w.get_root(r_def))
    } {
        w.pop_roots_to(mark);
        return step.write_done(val);
    }
    let map = w.get_root(r_map);
    let key = w.get_root(r_key);
    let def = w.get_root(r_def);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::GetOrInsert, map, key, def, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_compare_structural_default_start(
    worker: *mut OSWorker,
    ordering_enum: Option<ThinPtr<EnumObject>>,
    compare_iface: Option<ThinPtr<InterfaceObject>>,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let lhs = value_from_parts(lhs_hdr, lhs_pay);
    let rhs = value_from_parts(rhs_hdr, rhs_pay);
    if let Ok(ord) = unsafe { compare_structural_fast(w, compare_iface, lhs, rhs) } {
        return step.write_done(ordering_to_baml_value(w, ordering_enum, ord));
    }
    start_with_2_roots(
        w,
        lhs,
        rhs,
        |r_l, r_r| {
            DriverState::Compare(CompareDriver {
                ordering_enum,
                compare_iface,
                frames: Vec::new(),
                active: Vec::new(),
                pending: Some((r_l, r_r, false)),
            })
        },
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_hash_structural_default_start(
    worker: *mut OSWorker,
    hasher_iface: Option<ThinPtr<InterfaceObject>>,
    equals_iface: Option<ThinPtr<InterfaceObject>>,
    val_hdr: usize,
    val_pay: usize,
    state_hdr: usize,
    state_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    // Root `val` and `state` across `hash_structural_fast`: hashing a `Map`
    // entry allocates a temporary `DefaultHasher` before potentially hitting a
    // nested custom `Equals.hash` override and returning `Err(NeedsResumable)`.
    let mark = w.root_mark();
    let r_val = w.push_root(value_from_parts(val_hdr, val_pay));
    let r_state = w.push_root(value_from_parts(state_hdr, state_pay));
    if unsafe { hash_structural_fast(w, equals_iface, w.get_root(r_val), w.get_root(r_state)) }
        .is_ok()
    {
        w.pop_roots_to(mark);
        return step.write_done(Value::NULL);
    }
    let val = w.get_root(r_val);
    let state = w.get_root(r_state);
    w.pop_roots_to(mark);
    start_with_2_roots(
        w,
        val,
        state,
        |r_v, r_s| {
            DriverState::HashStructural(HashStructuralDriver {
                hasher_iface,
                equals_iface,
                r_state: r_s,
                buf: Vec::with_capacity(64),
                frames: Vec::new(),
                active: Vec::new(),
                pending: Some((r_v, false)),
                pending_custom_hash_r_val: None,
                finishing_flush: false,
            })
        },
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_dispatch_binary_op_start(
    worker: *mut OSWorker,
    op_ifaces: *const Option<ThinPtr<InterfaceObject>>,
    op_tag: i64,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let lhs = value_from_parts(lhs_hdr, lhs_pay);
    let rhs = value_from_parts(rhs_hdr, rhs_pay);
    match unsafe { dispatch_binary_op_fast(w, op_ifaces, op_tag, lhs, rhs) } {
        DispatchBinaryFast::Done(val) => step.write_done(val),
        DispatchBinaryFast::TailCall { fn_ptr, lhs, rhs } => {
            step.write_tail_call(fn_ptr, [lhs, rhs], 2, Value::NULL, 0)
        }
    }
}

/// Starts a resumable JSON decode from an already-parsed [`serde_json::Value`].
pub(crate) unsafe fn start_json_parse_from_node(
    w: &mut OSWorker,
    node: serde_json::Value,
    ty: *const TypeObject,
    skip_top_custom_hook: bool,
    step: &mut HookStepOut,
) -> u8 {
    match unsafe { parse_serde_json_fast(w, &node, ty, skip_top_custom_hook) } {
        Ok(val) => step.write_done(val),
        Err(FastDecodeErr::Decode(err)) => {
            throw_json_decode_error(w, &err);
            step.write_done(Value::NULL)
        }
        Err(FastDecodeErr::NeedsResumable) => {
            let mark = w.root_mark();
            let pool = RootPool::new(w);
            let driver = DriverState::JsonDecode(JsonDecodeDriver::new(
                node,
                OwnedJsonTy::from_ptr(ty),
                skip_top_custom_hook,
            ));
            start_driver(w, &pool, mark, driver, step)
        }
    }
}

/// Starts a resumable JSON decode from a raw UTF-8 JSON string (used by `cli_entry`).
pub(crate) unsafe fn start_json_parse_from_str(
    w: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
    skip_top_custom_hook: bool,
    step: &mut HookStepOut,
) -> u8 {
    let node: serde_json::Value = match serde_json::from_str(raw) {
        Ok(n) => n,
        Err(e) => {
            throw_json_parse_error(w, &format!("invalid JSON: {e}"));
            return step.write_done(Value::NULL);
        }
    };
    unsafe { start_json_parse_from_node(w, node, ty, skip_top_custom_hook, step) }
}

unsafe fn json_parse_start_impl(
    w: &mut OSWorker,
    json_str: Value,
    ty: *const TypeObject,
    skip_top_custom_hook: bool,
    step: &mut HookStepOut,
) -> u8 {
    let Some(raw) = (unsafe { read_str(json_str) }) else {
        throw_json_parse_error(w, "expected string input");
        return step.write_done(Value::NULL);
    };
    let owned = raw.to_string();
    unsafe { start_json_parse_from_str(w, &owned, ty, skip_top_custom_hook, step) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse_start(
    worker: *mut OSWorker,
    json_hdr: usize,
    json_pay: usize,
    ty: *const TypeObject,
    step: *mut HookStepOut,
) -> u8 {
    unsafe {
        json_parse_start_impl(
            &mut *worker,
            value_from_parts(json_hdr, json_pay),
            ty,
            false,
            init_step_out(step),
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse_structural_start(
    worker: *mut OSWorker,
    json_hdr: usize,
    json_pay: usize,
    ty: *const TypeObject,
    step: *mut HookStepOut,
) -> u8 {
    unsafe {
        json_parse_start_impl(
            &mut *worker,
            value_from_parts(json_hdr, json_pay),
            ty,
            true,
            init_step_out(step),
        )
    }
}

unsafe fn json_stringify_start_impl(
    w: &mut OSWorker,
    val: Value,
    ty: *const TypeObject,
    skip_top_custom_hook: bool,
    step: &mut HookStepOut,
) -> u8 {
    match unsafe { stringify_json_value_fast(w, val, ty, skip_top_custom_hook) } {
        Ok(s) => step.write_done(w.alloc_string_val(&s)),
        Err(FastSerializeErr::Serialize(err)) => {
            throw_json_serialization_error(w, &err);
            step.write_done(Value::NULL)
        }
        Err(FastSerializeErr::NeedsResumable) => start_with_1_root(
            w,
            val,
            |r_v| {
                DriverState::JsonStringify(JsonStringifyDriver::new(
                    r_v,
                    OwnedJsonTy::from_ptr(ty),
                    skip_top_custom_hook,
                ))
            },
            step,
        ),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_stringify_start(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
    step: *mut HookStepOut,
) -> u8 {
    unsafe {
        json_stringify_start_impl(
            &mut *worker,
            value_from_parts(val_hdr, val_pay),
            ty,
            false,
            init_step_out(step),
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_stringify_structural_start(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
    step: *mut HookStepOut,
) -> u8 {
    unsafe {
        json_stringify_start_impl(
            &mut *worker,
            value_from_parts(val_hdr, val_pay),
            ty,
            true,
            init_step_out(step),
        )
    }
}
