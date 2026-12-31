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
    collections::HashSet,
    ffi::c_void,
    fmt::Write as _,
    marker::PhantomData,
    ptr::{self, NonNull},
    sync::atomic::{AtomicU32, Ordering},
};

use baml_type::{RealizedTy, TyTemplate};
use bex2_abi::{
    HookStepOut, OSWorker, RtPanic, VirtualFrameArgs, WellKnownClass, array_storage_data_ptr,
    instance_slots_ptr, rust_instance_to_value, tuple_data_ptr, value_as_raw_ptr, value_from_parts,
    value_layout, value_raw_payload,
};
use bex2_heap_types::{
    AbiPtr, ArrayObject, CellObject, ClassObject, EnumObject, InstanceObject, InterfaceObject,
    MapObject, ObjectLayout, RustInstanceData, RustInstanceObject, RustPayloadVTable, ThinPtr,
    TupleObject, TypeAliasObject, TypeHead, TypeObject, Value, usize_from_u64,
};

use crate::{
    json::{
        DecodeErr, FastDecodeErr, FastSerializeErr, JsonNode, JsonReadOpts, JsonTy, JsonWriteOpts,
        SerializeErr, alloc_typed_map, alloc_typed_tuple_from_roots, check_map_key_type_decodable,
        check_map_key_type_serializable, collect_instance_encode_fields_rooted, empty_value_for_ty,
        encode_map_key_str, extract_decode_error_instance, field_json_key, json_alias_head,
        parse_json_map_key, parse_json_node_depth_fast, parse_json_node_fast, realize_json_ty,
        realize_json_ty_to_type_ptr, select_tagged_union_member, select_union_member_structurally,
        store_class_type_args, throw_json_decode_error, throw_json_parse_error,
        throw_json_serialization_error, ty_accepts_null, ty_is_null, validate_indent,
        value_to_json_node_fast, value_to_json_node_with_active_fast,
    },
    ops::{
        DispatchBinaryFast, FORMAT_MAX_BYTES, FastHashErr, HookKind, MAX_RECURSION_DEPTH,
        NeedsResumable, array_join_fast, array_push, compare_structural_depth_fast,
        compare_structural_fast, dispatch_binary_op_fast, find_equals_hash_method_idx,
        finish_default_hasher_via_class, fold_hash_u32, format_error_value_structural,
        format_stack_trace_value, format_value_fast, format_value_into, hash_structural_depth_fast,
        hash_structural_fast, hash_value_depth_fast, hash_value_fast, instance_class_ref,
        is_concrete_media_class, is_default_hasher, lock_container_rooted, lookup_class_hook,
        lookup_custom_enum_hook, lookup_structural_iface, map_capacity_locked,
        map_collect_locked_candidates, map_collect_seqlock_candidates_rooted,
        map_entry_value_if_key_unchanged, map_finish_get_or_insert_locked,
        map_finish_remove_locked, map_finish_set_locked, map_get_fast, map_get_or_insert_fast,
        map_get_or_null_fast, map_has_fast, map_init_empty_locked, map_lookup_seqlock_fast,
        map_probe_locked, map_rehash_locked, map_remove_fast, map_set_fast,
        new_default_hasher_via_class, ordering_from_baml_value, ordering_to_baml_value,
        push_framed_hash_bytes, read_inst_slot, read_str, resolve_custom_enum_from_json_hook,
        resolve_custom_from_json_hook, resolve_custom_interface_method, resolve_virtual_trampoline,
        sentinel_type_ptr_for_realized, snapshot_array_len_and_storage,
        snapshot_map_entries_rooted, splitmix64, unlock_container, unwrap_cells,
        value_eq_depth_fast, value_eq_fast, write_default_hasher_via_class,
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
        eq_fn: None,
        hash_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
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
        let unk_ty = w.sentinels().unknown_type;
        let arr = w.alloc_array_val(8, unk_ty);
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

    /// Snapshots all live `(key, value)` entries of a `MapObject` into `self` via seqlock.
    fn push_map_entries_snapshot(&self, w: &mut OSWorker, map_val: Value) -> Vec<(usize, usize)> {
        let tmark = w.root_mark();
        let tr_map = w.push_root(map_val);
        let raw_entries = unsafe { snapshot_map_entries_rooted(w, tr_map) };
        let tmp: Vec<(usize, usize)> = raw_entries
            .into_iter()
            .map(|(k, v, _)| (w.push_root(k), w.push_root(v)))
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

    fn push_map_entries_with_hashes_snapshot(
        &self,
        w: &mut OSWorker,
        map_val: Value,
    ) -> Vec<(usize, usize, u32)> {
        let tmark = w.root_mark();
        let tr_map = w.push_root(map_val);
        let raw_entries = unsafe { snapshot_map_entries_rooted(w, tr_map) };
        let tmp: Vec<(usize, usize, u32)> = raw_entries
            .into_iter()
            .map(|(k, v, h)| (w.push_root(k), w.push_root(v), h))
            .collect();
        let mut out = Vec::with_capacity(tmp.len());
        for (tk, tv, h) in tmp {
            let rk = self.push(w, w.get_root(tk));
            let rv = self.push(w, w.get_root(tv));
            out.push((rk, rv, h));
        }
        w.pop_roots_to(tmark);
        out
    }

    fn push_indexed_pairs_from_raw(
        &self,
        w: &mut OSWorker,
        raw: Vec<(usize, Value, Value)>,
    ) -> Vec<(usize, usize, usize)> {
        let tmark = w.root_mark();
        let tmp: Vec<(usize, usize, usize)> = raw
            .into_iter()
            .map(|(ei, a, b)| (ei, w.push_root(a), w.push_root(b)))
            .collect();
        let mut out = Vec::with_capacity(tmp.len());
        for (ei, ta, tb) in tmp {
            let ra = self.push(w, w.get_root(ta));
            let rb = self.push(w, w.get_root(tb));
            out.push((ei, ra, rb));
        }
        w.pop_roots_to(tmark);
        out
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

    #[inline]
    fn set(&self, w: &OSWorker, idx: usize, val: Value) {
        let cur_arr = value_as_raw_ptr(w.get_root(self.r_arr)).cast::<ArrayObject>();
        let (_, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*data.add(idx) }, val);
    }
}

/// Pending zero-Rust-frame BAML call described purely via `RootPool` indices so
/// allocating `DriverState` afterwards can safely trigger Cheney GC.
struct HookCall {
    fn_ptr: *const c_void,
    arg_roots: [Option<usize>; 2],
    argc: usize,
    type_args_root: Option<usize>,
    type_arg_count: usize,
}

impl HookCall {
    fn one_arg(fn_ptr: *const c_void, r_arg0: usize) -> Self {
        Self {
            fn_ptr,
            arg_roots: [Some(r_arg0), None],
            argc: 1,
            type_args_root: None,
            type_arg_count: 0,
        }
    }

    fn two_args(fn_ptr: *const c_void, r_arg0: usize, r_arg1: usize) -> Self {
        Self {
            fn_ptr,
            arg_roots: [Some(r_arg0), Some(r_arg1)],
            argc: 2,
            type_args_root: None,
            type_arg_count: 0,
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
    let mut frame = VirtualFrameArgs {
        count: 0,
        appended: 0,
        spilled: AbiPtr::default(),
    };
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
            &raw mut frame,
        )
    };
    if fn_ptr.is_null() {
        return None;
    }
    let n_frame = usize_from_u64(frame.count);
    let frame_ta = if n_frame > frame_ta.len() {
        // SAFETY: Nothing has prepared a call or collected since the resolution.
        unsafe { std::slice::from_raw_parts(frame.spilled.get(), n_frame) }
    } else {
        &frame_ta[..n_frame]
    };
    let type_args_root = if n_frame > 0 {
        let ta_mark = w.root_mark();
        for &tv in frame_ta {
            w.push_root(tv);
        }
        let ty_ty = w.sentinels().type_type;
        let ta_arr = w.alloc_array_val(n_frame, ty_ty);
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
        type_arg_count: n_frame,
    })
}

/// Resolves a call of the custom `kind` method of the enum of variant `r_recv`,
/// or `None` if the enum has the structural default.
unsafe fn resolve_enum_hook_call(
    w: &mut OSWorker,
    pool: &RootPool,
    r_recv: usize,
    kind: HookKind,
    r_arg1: Option<usize>,
) -> Option<HookCall> {
    let (iface, method_idx) = unsafe { lookup_custom_enum_hook(w, pool.get(w, r_recv), kind) }?;
    let method_idx = u32::try_from(method_idx).expect("method index fits u32");
    unsafe { resolve_virtual_hook_call(w, pool, r_recv, Some(iface), method_idx, r_arg1) }
}

/// Resolves a structural hook call (`ToString`, `ToJson`, `Eq`, `Hash`) on an
/// instance `r_recv` of `cls`: checks the O(1) unconditional `$hook.*` adapter
/// first, then falls back to type-aware `impl_rule` dispatch for generic classes
/// (`*cls.type_args() > 0`) so specialized/conditional overrides fire even when
/// nested inside containers or fields while non-matching instantiations remain
/// on structural fallback.
unsafe fn resolve_instance_hook_call(
    w: &mut OSWorker,
    pool: &RootPool,
    cls: bex2_heap_types::Ref<'_, ClassObject>,
    r_recv: usize,
    kind: HookKind,
    r_arg1: Option<usize>,
) -> Option<HookCall> {
    if let Some(fn_ptr) = lookup_class_hook(w, cls, kind) {
        return Some(match r_arg1 {
            Some(r1) => HookCall::two_args(fn_ptr.cast::<c_void>(), r_recv, r1),
            None => HookCall::one_arg(fn_ptr.cast::<c_void>(), r_recv),
        });
    }
    if *cls.type_args() == 0 {
        return None;
    }
    let (iface, method_idx) = lookup_structural_iface(w, kind)?;
    unsafe { resolve_custom_interface_method(w, pool.get(w, r_recv), Some(iface), method_idx) }?;
    unsafe {
        resolve_virtual_hook_call(
            w,
            pool,
            r_recv,
            Some(iface),
            u32::try_from(method_idx).expect("structural method index fits u32"),
            r_arg1,
        )
    }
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
                        if unsafe {
                            crate::ops::has_custom_structural_hook(w, cls_ref, val, HookKind::Hash)
                        } {
                            let hasher = unsafe { new_default_hasher_via_class(w) };
                            if w.has_exception() || hasher.is_null() {
                                self.active.pop();
                                return DriverStep::Done(Ok(1));
                            }
                            let r_hasher = pool.push(w, hasher);
                            let live_inst = unsafe {
                                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                                    value_as_raw_ptr(pool.get(w, r_val)).cast(),
                                ))
                            };
                            let live_cls = unsafe { live_inst.as_ref().class().as_ref() };
                            if let Some(call) = unsafe {
                                resolve_instance_hook_call(
                                    w,
                                    pool,
                                    live_cls,
                                    r_val,
                                    HookKind::Hash,
                                    Some(r_hasher),
                                )
                            } {
                                self.frames.push(HashFrame::AfterCustomHook { r_hasher });
                                return DriverStep::Call(call);
                            }
                            self.active.pop();
                            return DriverStep::Done(Ok(1));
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
                        if unsafe {
                            crate::ops::has_custom_structural_hook(w, cls_ref, val, HookKind::Hash)
                        } {
                            let hasher = unsafe { new_default_hasher_via_class(w) };
                            if w.has_exception() || hasher.is_null() {
                                return DriverStep::Done(Ok(1));
                            }
                            let r_hasher = pool.push(w, hasher);
                            let live_ri = unsafe {
                                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                                    value_as_raw_ptr(pool.get(w, r_val)).cast(),
                                ))
                            };
                            let live_cls = unsafe { live_ri.as_ref().class().as_ref() };
                            if let Some(call) = unsafe {
                                resolve_instance_hook_call(
                                    w,
                                    pool,
                                    live_cls,
                                    r_val,
                                    HookKind::Hash,
                                    Some(r_hasher),
                                )
                            } {
                                self.active.push(r_val);
                                self.frames.push(HashFrame::AfterCustomHook { r_hasher });
                                return DriverStep::Call(call);
                            }
                            return DriverStep::Done(Ok(1));
                        }
                        unreachable!("hash_value_depth_fast handles non-hooked RustInstance");
                    }
                    Some(ObjectLayout::EnumVariant) => {
                        if unsafe { lookup_custom_enum_hook(w, val, HookKind::Hash) }.is_some() {
                            let hasher = unsafe { new_default_hasher_via_class(w) };
                            if w.has_exception() || hasher.is_null() {
                                return DriverStep::Done(Ok(1));
                            }
                            let r_hasher = pool.push(w, hasher);
                            if let Some(call) = unsafe {
                                resolve_enum_hook_call(
                                    w,
                                    pool,
                                    r_val,
                                    HookKind::Hash,
                                    Some(r_hasher),
                                )
                            } {
                                self.active.push(r_val);
                                self.frames.push(HashFrame::AfterCustomHook { r_hasher });
                                return DriverStep::Call(call);
                            }
                            return DriverStep::Done(Ok(1));
                        }
                        unreachable!("hash_value_depth_fast handles non-hooked EnumVariant");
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
// Sub-Machine 2: FormatDriver (`ToString` + `NB-56` Cycle & Byte Cap)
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
    /// `buf` length where nested output stops.
    end: usize,
    pending: Option<(usize, bool, bool)>,
}

impl FormatDriver {
    fn new(r_val: usize, skip_top_hook: bool) -> Self {
        Self {
            buf: String::new(),
            frames: Vec::new(),
            active: Vec::new(),
            end: FORMAT_MAX_BYTES,
            pending: Some((r_val, skip_top_hook, false)),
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
            let s = unsafe { read_str(ret).unwrap_or("") };
            if !self.frames.is_empty() && self.buf.len() + s.len() > self.end {
                self.end = self.buf.len();
                self.buf.push_str("<...>");
            } else {
                self.buf.push_str(s);
            }
        }

        loop {
            if let Some((r_val, skip_hook, nested)) = self.pending.take() {
                // Delegate leaves, cycles, budget caps, and non-hooked subtrees to `format_value_into`.
                let mut active = self
                    .active
                    .iter()
                    .map(|&r| value_raw_payload(pool.get(w, r)))
                    .collect();
                let fast = unsafe {
                    format_value_into(
                        w,
                        pool.get(w, r_val),
                        self.frames.len(),
                        skip_hook,
                        nested,
                        &mut active,
                        &mut self.end,
                        &mut self.buf,
                    )
                };
                if fast.is_ok() {
                    continue;
                }

                // Only non-cyclic containers and hooks within the limits get here.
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
                        self.pending = Some((pool.push(w, inner), skip_hook, nested));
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
                            && let Some(call) = unsafe {
                                resolve_instance_hook_call(
                                    w,
                                    pool,
                                    cls_ref,
                                    r_val,
                                    HookKind::ToString,
                                    None,
                                )
                            }
                        {
                            self.frames.push(FormatFrame::AfterToStringHook);
                            return DriverStep::Call(call);
                        }
                        self.buf.push_str(cls_ref.name());
                        if cls_ref.fields().is_empty() || is_concrete_media_class(cls_ref) {
                            self.active.pop();
                        } else {
                            self.buf.push_str(" { ");
                            self.frames.push(FormatFrame::Instance {
                                r_inst: r_val,
                                class,
                                idx: 0,
                            });
                        }
                    }
                    Some(ObjectLayout::RustInstance) => {
                        let cls_ref = unsafe { instance_class_ref(val).unwrap_unchecked() };
                        self.active.push(r_val);
                        if !skip_hook
                            && let Some(call) = unsafe {
                                resolve_instance_hook_call(
                                    w,
                                    pool,
                                    cls_ref,
                                    r_val,
                                    HookKind::ToString,
                                    None,
                                )
                            }
                        {
                            self.frames.push(FormatFrame::AfterToStringHook);
                            return DriverStep::Call(call);
                        }
                        self.buf.push_str(cls_ref.name());
                        self.active.pop();
                    }
                    Some(ObjectLayout::EnumVariant) => {
                        let call = unsafe {
                            resolve_enum_hook_call(w, pool, r_val, HookKind::ToString, None)
                        };
                        self.active.push(r_val);
                        self.frames.push(FormatFrame::AfterToStringHook);
                        return DriverStep::Call(
                            call.expect("format_value_into handles non-hooked EnumVariant"),
                        );
                    }
                    _ => unreachable!("format_value_into handles all non-container layouts"),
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
                    } else if self.buf.len() >= self.end {
                        if *idx > 0 {
                            self.buf.push_str(", ");
                        }
                        self.buf.push_str("<...>]");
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
                        self.pending = Some((pool.push(w, elem), false, true));
                    }
                }
                FormatFrame::Tuple { r_tup, idx, len } => {
                    if *idx >= *len {
                        if *len == 1 {
                            self.buf.push(',');
                        }
                        self.buf.push(')');
                        self.frames.pop();
                        self.active.pop();
                    } else if self.buf.len() >= self.end {
                        if *idx > 0 {
                            self.buf.push_str(", ");
                        }
                        self.buf.push_str("<...>)");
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
                        self.pending = Some((pool.push(w, elem), false, true));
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
                    } else if !*doing_val && self.buf.len() >= self.end {
                        if *idx > 0 {
                            self.buf.push_str(", ");
                        }
                        self.buf.push_str("<...>}");
                        self.frames.pop();
                        self.active.pop();
                    } else if !*doing_val {
                        if *idx > 0 {
                            self.buf.push_str(", ");
                        }
                        *doing_val = true;
                        self.pending = Some((entries[*idx].0, false, true));
                    } else {
                        self.buf.push_str(": ");
                        let r_v = entries[*idx].1;
                        *idx += 1;
                        *doing_val = false;
                        self.pending = Some((r_v, false, true));
                    }
                }
                FormatFrame::Instance { r_inst, class, idx } => {
                    let cls_ref = unsafe { class.as_ref() };
                    let fields = cls_ref.fields();
                    if *idx >= fields.len() {
                        self.buf.push_str(" }");
                        self.frames.pop();
                        self.active.pop();
                    } else if self.buf.len() >= self.end {
                        if *idx > 0 {
                            self.buf.push_str(", ");
                        }
                        self.buf.push_str("<...> }");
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
                        self.pending = Some((pool.push(w, fv), false, true));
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

enum FormatOpDriverMode {
    ReturnString,
    Eprintln {
        level: u8,
    },
    ArrayJoin {
        r_arr: usize,
        sep: String,
        idx: usize,
        acc: String,
    },
}

struct FormatOpDriver {
    sub: Option<FormatDriver>,
    mode: FormatOpDriverMode,
}

impl FormatOpDriver {
    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        mut hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        loop {
            if let Some(sub) = self.sub.as_mut() {
                match sub.step(w, pool, hook_ret.take()) {
                    DriverStep::Call(c) => return DriverStep::Call(c),
                    DriverStep::Done(rendered) => {
                        self.sub = None;
                        match &mut self.mode {
                            FormatOpDriverMode::ReturnString => {
                                return DriverStep::Done(w.alloc_string_val(&rendered));
                            }
                            FormatOpDriverMode::Eprintln { level } => {
                                let level = *level;
                                w.in_native(|| {
                                    write_baml_log_line(level, &rendered);
                                });
                                return DriverStep::Done(Value::NULL);
                            }
                            FormatOpDriverMode::ArrayJoin { acc, .. } => {
                                acc.push_str(&rendered);
                            }
                        }
                    }
                }
            }

            match &mut self.mode {
                FormatOpDriverMode::ReturnString | FormatOpDriverMode::Eprintln { .. } => {
                    return DriverStep::Done(Value::NULL);
                }
                FormatOpDriverMode::ArrayJoin {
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
            }
        }
    }
}

// ============================================================================
// Sub-Machine 3: EqDriver (Structural Equality with Custom `Equals` & `Hash` Hooks)
// ============================================================================

enum MapEntryStage {
    NextEntry,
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
        entries: Vec<(usize, usize, u32)>,
        r_other: usize,
        idx: usize,
        cur_rk: usize,
        cur_rv: usize,
        stage: MapEntryStage,
    },
    /// Isolates candidate key comparison so `false` advances to the next candidate
    /// instead of failing the outer `EqDriver`.
    CandidateBarrier,
    AfterEqHook,
}

impl EqFrame {
    #[inline]
    const fn tracks_active(&self) -> bool {
        matches!(
            self,
            Self::Instance { .. } | Self::Array { .. } | Self::Tuple { .. } | Self::Map { .. }
        )
    }
}

/// Maximum number of proven-equal non-hooked container pairs memoized per [`EqDriver`].
const EQ_DRIVER_MAX_SEEN_EQUAL: usize = 65_536;

struct EqDriver {
    frames: Vec<EqFrame>,
    active: Vec<(usize, usize)>,
    /// Parallel to `active`: `(used_hook, used_cycle)` for each open container frame.
    active_flags: Vec<(bool, bool)>,
    /// Rooted proven-equal non-hooked, non-cycle-dependent container pairs (`RootPool` slots).
    seen_roots: Vec<(usize, usize)>,
    /// Normalized `(min_payload, max_payload)` index of `seen_roots` valid for `seen_epoch`.
    seen_index: HashSet<(u64, u64)>,
    seen_epoch: u64,
    pending_pair: Option<(usize, usize)>,
    pending_res: Option<bool>,
}

struct PoppedActiveEq {
    r_l: usize,
    r_r: usize,
    used_hook: bool,
    used_cycle: bool,
}

impl EqDriver {
    fn new(r_l: usize, r_r: usize) -> Self {
        Self {
            frames: Vec::new(),
            active: Vec::new(),
            active_flags: Vec::new(),
            seen_roots: Vec::new(),
            seen_index: HashSet::new(),
            seen_epoch: 0,
            pending_pair: Some((r_l, r_r)),
            pending_res: None,
        }
    }

    #[inline]
    fn push_active(&mut self, r_l: usize, r_r: usize) {
        self.active.push((r_l, r_r));
        self.active_flags.push((false, false));
    }

    #[inline]
    fn pop_frame(&mut self) -> Option<(EqFrame, Option<PoppedActiveEq>)> {
        let f = self.frames.pop()?;
        let popped = if f.tracks_active() {
            let (r_l, r_r) = self.active.pop()?;
            let (used_hook, used_cycle) = self.active_flags.pop().unwrap_or((true, true));
            if let Some(parent_flags) = self.active_flags.last_mut() {
                parent_flags.0 |= used_hook;
                parent_flags.1 |= used_cycle;
            }
            Some(PoppedActiveEq {
                r_l,
                r_r,
                used_hook,
                used_cycle,
            })
        } else {
            None
        };
        Some((f, popped))
    }

    #[inline]
    fn finish_container_frame_equal(&mut self, w: &OSWorker, pool: &RootPool) {
        if let Some((_, Some(popped))) = self.pop_frame()
            && !popped.used_hook
            && !popped.used_cycle
        {
            self.record_seen_equal(w, pool, popped.r_l, popped.r_r);
        }
    }

    /// Invalidates all memoized structural equalities after a custom BAML hook runs
    /// (since the hook may mutate heap objects or have observable side effects) and
    /// marks the enclosing frame as hook-dependent.
    #[inline]
    fn on_custom_hook_ran(&mut self) {
        self.seen_roots.clear();
        self.seen_index.clear();
        if let Some(flags) = self.active_flags.last_mut() {
            flags.0 = true;
        }
    }

    fn ensure_seen_fresh(&mut self, w: &OSWorker, pool: &RootPool) {
        let epoch = w.heap().gc_epoch();
        if epoch != self.seen_epoch {
            self.seen_index.clear();
            for &(rl, rr) in &self.seen_roots {
                let lp = value_raw_payload(pool.get(w, rl));
                let rp = value_raw_payload(pool.get(w, rr));
                self.seen_index.insert((lp.min(rp), lp.max(rp)));
            }
            self.seen_epoch = epoch;
        }
    }

    fn is_seen_equal(&mut self, w: &OSWorker, pool: &RootPool, lp: u64, rp: u64) -> bool {
        if self.seen_roots.is_empty() {
            return false;
        }
        self.ensure_seen_fresh(w, pool);
        self.seen_index.contains(&(lp.min(rp), lp.max(rp)))
    }

    fn record_seen_equal(&mut self, w: &OSWorker, pool: &RootPool, r_l: usize, r_r: usize) {
        if self.seen_roots.len() >= EQ_DRIVER_MAX_SEEN_EQUAL {
            return;
        }
        self.ensure_seen_fresh(w, pool);
        let lp = value_raw_payload(pool.get(w, r_l));
        let rp = value_raw_payload(pool.get(w, r_r));
        if self.seen_index.insert((lp.min(rp), lp.max(rp))) {
            self.seen_roots.push((r_l, r_r));
        }
    }

    #[inline]
    fn is_active_pair(&self, w: &OSWorker, pool: &RootPool, lp: u64, rp: u64) -> bool {
        self.active.iter().any(|&(rl, rr)| {
            value_raw_payload(pool.get(w, rl)) == lp && value_raw_payload(pool.get(w, rr)) == rp
        })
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
                    self.on_custom_hook_ran();
                    self.pending_res = Some(ret.as_boolean().unwrap_or(false));
                }
                _ => return DriverStep::Done(false),
            }
        }

        loop {
            if let Some(eq) = self.pending_res.take() {
                if !eq {
                    let mut hit_barrier = false;
                    while let Some((f, _)) = self.pop_frame() {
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
                if vl.is_object() && vr.is_object() {
                    let lp = value_raw_payload(vl);
                    let rp = value_raw_payload(vr);
                    if lp == rp {
                        self.pending_res = Some(true);
                        continue;
                    }
                    if self.is_seen_equal(w, pool, lp, rp) {
                        self.pending_res = Some(true);
                        continue;
                    }
                }
                // Delegate leaves, layout/class/type_args/length mismatches, and empty
                // containers to `value_eq_depth_fast` at `MAX_RECURSION_DEPTH` BEFORE the
                // active-pair shortcut so hook-mutated map/array lengths are still rejected.
                let mut empty_active = Vec::new();
                let fast = unsafe {
                    value_eq_depth_fast(w, vl, vr, MAX_RECURSION_DEPTH, &mut empty_active)
                };
                if let Ok(eq) = fast {
                    if w.has_exception() {
                        return DriverStep::Done(false);
                    }
                    self.pending_res = Some(eq);
                    continue;
                }

                // Only Cell / Instance / RustInstance (hooked) / Array / Tuple / Map can return `NeedsResumable`.
                let vl = pool.get(w, r_l);
                let vr = pool.get(w, r_r);
                if vl.is_object()
                    && vr.is_object()
                    && self.is_active_pair(w, pool, value_raw_payload(vl), value_raw_payload(vr))
                {
                    if let Some(flags) = self.active_flags.last_mut() {
                        flags.1 = true;
                    }
                    self.pending_res = Some(true);
                    continue;
                }
                let ll = unsafe { value_layout(vl) };
                let rl = unsafe { value_layout(vr) };
                if ll == Some(ObjectLayout::Cell) || rl == Some(ObjectLayout::Cell) {
                    // Unwrap consecutive Cells without GC allocations, breaking cycles
                    // (e.g. a self-referencing Cell vs int) while allowing long acyclic chains.
                    let mut seen = HashSet::new();
                    let (mut cur_l, mut cur_r) = (vl, vr);
                    let mut hit_cycle = false;
                    loop {
                        let c_ll = unsafe { value_layout(cur_l) };
                        let c_rl = unsafe { value_layout(cur_r) };
                        if c_ll != Some(ObjectLayout::Cell) && c_rl != Some(ObjectLayout::Cell) {
                            break;
                        }
                        // The same object on both sides is equal, even inside a cycle.
                        if cur_l.is_object()
                            && cur_r.is_object()
                            && value_raw_payload(cur_l) == value_raw_payload(cur_r)
                        {
                            break;
                        }
                        let key = (
                            if cur_l.is_object() {
                                value_raw_payload(cur_l)
                            } else {
                                0
                            },
                            if cur_r.is_object() {
                                value_raw_payload(cur_r)
                            } else {
                                0
                            },
                        );
                        if !seen.insert(key) {
                            hit_cycle = true;
                            break;
                        }
                        if c_ll == Some(ObjectLayout::Cell) {
                            cur_l = unsafe {
                                (*value_as_raw_ptr(cur_l).cast::<CellObject>())
                                    .value
                                    .get_relaxed()
                            };
                        }
                        if c_rl == Some(ObjectLayout::Cell) {
                            cur_r = unsafe {
                                (*value_as_raw_ptr(cur_r).cast::<CellObject>())
                                    .value
                                    .get_relaxed()
                            };
                        }
                    }
                    if hit_cycle {
                        self.pending_res = Some(false);
                    } else {
                        self.pending_pair = Some(pool.push_pair(w, cur_l, cur_r));
                    }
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
                        if let Some(call) = unsafe {
                            resolve_instance_hook_call(
                                w,
                                pool,
                                cls_ref,
                                r_l,
                                HookKind::Eq,
                                Some(r_r),
                            )
                        } {
                            self.frames.push(EqFrame::AfterEqHook);
                            return DriverStep::Call(call);
                        }
                        self.push_active(r_l, r_r);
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
                        if let Some(call) = unsafe {
                            resolve_instance_hook_call(
                                w,
                                pool,
                                cls_ref,
                                r_l,
                                HookKind::Eq,
                                Some(r_r),
                            )
                        } {
                            self.frames.push(EqFrame::AfterEqHook);
                            return DriverStep::Call(call);
                        }
                        unreachable!("value_eq_depth_fast handles non-hooked RustInstance");
                    }
                    Some(ObjectLayout::EnumVariant) => {
                        let a = value_as_raw_ptr(vl).cast::<bex2_heap_types::EnumVariantObject>();
                        let b = value_as_raw_ptr(vr).cast::<bex2_heap_types::EnumVariantObject>();
                        if unsafe { (*a).owner != (*b).owner } {
                            self.pending_res = Some(false);
                            continue;
                        }
                        if let Some(call) =
                            unsafe { resolve_enum_hook_call(w, pool, r_l, HookKind::Eq, Some(r_r)) }
                        {
                            self.frames.push(EqFrame::AfterEqHook);
                            return DriverStep::Call(call);
                        }
                        self.pending_res = Some(unsafe { (*a).index == (*b).index });
                    }
                    Some(ObjectLayout::Array) => {
                        self.push_active(r_l, r_r);
                        self.frames.push(EqFrame::Array { r_l, r_r, idx: 0 });
                    }
                    Some(ObjectLayout::Tuple) => {
                        let ta = unsafe {
                            ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                                value_as_raw_ptr(vl).cast(),
                            ))
                        };
                        let len = unsafe { *ta.as_ref().len() } as usize;
                        self.push_active(r_l, r_r);
                        self.frames.push(EqFrame::Tuple {
                            r_l,
                            r_r,
                            idx: 0,
                            len,
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        let entries = pool.push_map_entries_with_hashes_snapshot(w, vl);
                        let mb = value_as_raw_ptr(pool.get(w, r_r)).cast::<MapObject>();
                        let len_b = unsafe {
                            (&*(&raw const (*mb).len).cast::<AtomicU32>()).load(Ordering::Acquire)
                        } as usize;
                        if entries.len() != len_b {
                            self.pending_res = Some(false);
                            continue;
                        }
                        self.push_active(r_l, r_r);
                        self.frames.push(EqFrame::Map {
                            entries,
                            r_other: r_r,
                            idx: 0,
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
                        self.finish_container_frame_equal(w, pool);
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
                        self.finish_container_frame_equal(w, pool);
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
                        self.finish_container_frame_equal(w, pool);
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
        let Some(EqFrame::Map { r_other, stage, .. }) = self.frames.last_mut() else {
            return;
        };
        let r_other = *r_other;
        let tmark = w.root_mark();
        let v_other = pool.get(w, r_other);
        let tr_other = w.push_root(v_other);
        let (raw_cands, _snapshot_epoch, _len, _used) =
            unsafe { map_collect_seqlock_candidates_rooted(w, tr_other, hash) };
        w.pop_roots_to(tmark);
        let raw_pairs: Vec<(Value, Value)> =
            raw_cands.into_iter().map(|(_, k, v)| (k, v)).collect();
        let candidates = pool.push_pairs_from_raw(w, raw_pairs);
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
            entries,
            idx,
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
                if *idx >= entries.len() {
                    self.finish_container_frame_equal(w, pool);
                    self.pending_res = Some(true);
                    return None;
                }
                let (rk, rv, stored_hash) = entries[*idx];
                *idx += 1;
                *cur_rk = rk;
                *cur_rv = rv;
                self.handle_map_key_hash_done(w, pool, Some(stored_hash));
                None
            }
            MapEntryStage::ComparingValue => unreachable!(),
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
pub(crate) enum MapOpKind {
    Has,
    GetOrNull,
    Get,
    SetReturningPrev,
    Remove,
    GetOrInsert,
}

#[derive(Clone, Copy)]
pub(crate) enum SyncMapHookKind {
    HashOrEq,
    ToString,
}

pub(crate) enum SyncHashErr {
    NeedsHook,
    Unhashable(String),
}

/// Runs [`EqDriver`] synchronously for hook-free deep/large/DAG values.
/// Returns `Err(NeedsResumable)` only when an actual custom `Equals` hook is hit.
pub(crate) fn value_eq_sync_fallback(
    w: &mut OSWorker,
    lhs: Value,
    rhs: Value,
) -> Result<bool, NeedsResumable> {
    let mark = w.root_mark();
    let t_l = w.push_root(lhs);
    let t_r = w.push_root(rhs);
    let pool = RootPool::new(w);
    let (r_l, r_r) = pool.push_pair(w, w.get_root(t_l), w.get_root(t_r));
    let res = match EqDriver::new(r_l, r_r).step(w, &pool, None) {
        DriverStep::Done(eq) => Ok(eq),
        DriverStep::Call(_) => Err(NeedsResumable),
    };
    w.pop_roots_to(mark);
    res
}

/// Runs [`HashDriver`] synchronously for hook-free deep/nested-map keys.
pub(crate) fn hash_value_sync_fallback(w: &mut OSWorker, val: Value) -> Result<u32, SyncHashErr> {
    let mark = w.root_mark();
    let t_v = w.push_root(val);
    let pool = RootPool::new(w);
    let r_v = pool.push(w, w.get_root(t_v));
    let res = match HashDriver::new(r_v).step(w, &pool, None) {
        DriverStep::Done(Ok(h)) => Ok(h),
        DriverStep::Done(Err(msg)) => Err(SyncHashErr::Unhashable(msg)),
        DriverStep::Call(_) => Err(SyncHashErr::NeedsHook),
    };
    w.pop_roots_to(mark);
    res
}

/// Runs [`MapOpDriver`] synchronously for hook-free deep/large/DAG/nested-map keys.
/// Returns `Err(SyncMapHookKind)` only when an actual custom `Hash`/`Equals`/`ToString` hook is hit.
pub(crate) fn map_op_sync_fallback(
    w: &mut OSWorker,
    kind: MapOpKind,
    map: Value,
    key: Value,
    val: Value,
) -> Result<Value, SyncMapHookKind> {
    let mark = w.root_mark();
    let t_map = w.push_root(map);
    let t_key = w.push_root(key);
    let t_val = w.push_root(val);
    let pool = RootPool::new(w);
    let r_map = pool.push(w, w.get_root(t_map));
    let r_key = pool.push(w, w.get_root(t_key));
    let r_val = pool.push(w, w.get_root(t_val));
    let mut driver = MapOpDriver::new(kind, r_map, r_key, r_val);
    let res = match driver.step(w, &pool, None) {
        DriverStep::Done(v) => Ok(v),
        DriverStep::Call(_) => Err(match driver.phase {
            MapOpPhase::FormatMissingKey(_) => SyncMapHookKind::ToString,
            _ => SyncMapHookKind::HashOrEq,
        }),
    };
    w.pop_roots_to(mark);
    res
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
        snapshot_len: u32,
        snapshot_used: u32,
        candidates: Vec<(usize, usize, usize)>,
        cand_idx: usize,
        eq: EqDriver,
    },
    MutCandidates {
        hash: u32,
        retries: u32,
        saved_epoch: u32,
        saved_len: u32,
        saved_used: u32,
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
    fn new(kind: MapOpKind, r_map: usize, r_key: usize, r_val: usize) -> Self {
        Self {
            kind,
            r_map,
            r_key,
            r_val,
            phase: MapOpPhase::HashKey(HashDriver::new(r_key)),
        }
    }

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
                            let v_key = pool.get(w, self.r_key);
                            let tr_map = w.push_root(v_map);
                            let tr_key = w.push_root(v_key);
                            if let Ok(found) =
                                unsafe { map_lookup_seqlock_fast(w, tr_map, tr_key, hash) }
                            {
                                w.pop_roots_to(tmark);
                                return self.finish_read_outcome(w, pool, found);
                            }
                            let (raw_cands, snapshot_epoch, snapshot_len, snapshot_used) =
                                unsafe { map_collect_seqlock_candidates_rooted(w, tr_map, hash) };
                            w.pop_roots_to(tmark);
                            let candidates = pool.push_indexed_pairs_from_raw(w, raw_cands);
                            if candidates.is_empty() {
                                return self.finish_read_outcome(w, pool, None);
                            }
                            let ck0 = candidates[0].1;
                            self.phase = MapOpPhase::ReadCandidates {
                                hash,
                                retries,
                                snapshot_epoch,
                                snapshot_len,
                                snapshot_used,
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
                            let cap = unsafe { map_capacity_locked(obj) };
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
                            let cur_key = pool.get(w, self.r_key);
                            if let Ok(probe_res) =
                                unsafe { map_probe_locked(w, obj, cur_key, hash) }
                            {
                                if let Some(done) =
                                    self.apply_mut_locked(w, pool, tr_map, obj, hash, probe_res)
                                {
                                    w.pop_roots_to(tmark);
                                    return DriverStep::Done(done);
                                }
                                w.pop_roots_to(tmark);
                                continue;
                            }
                            let (
                                raw_cands,
                                first_insert_bucket,
                                saved_epoch,
                                saved_len,
                                saved_used,
                            ) = unsafe { map_collect_locked_candidates(obj, hash) };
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
                                saved_len,
                                saved_used,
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
                    snapshot_len,
                    snapshot_used,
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
                            // In-place value updates to existing keys bump `epoch` for seqlock
                            // readers without changing the map's key structure; verify whether
                            // all snapshotted key slots remain intact before restarting lookup.
                            let tmark = w.root_mark();
                            let v_map = pool.get(w, self.r_map);
                            let tr_map = w.push_root(v_map);
                            let obj = unsafe { lock_container_rooted::<MapObject>(w, tr_map) };
                            let fresh_epoch = unsafe { (*obj).epoch.load(Ordering::Relaxed) };
                            let mut refreshed_vals: Vec<Value> =
                                Vec::with_capacity(candidates.len());
                            let mut structure_intact = unsafe { (*obj).len } == *snapshot_len
                                && unsafe { (*obj).used } == *snapshot_used;
                            if structure_intact {
                                for &(ei, rk, _) in candidates.iter() {
                                    if let Some(cur_val) = unsafe {
                                        map_entry_value_if_key_unchanged(
                                            obj,
                                            ei,
                                            *hash,
                                            pool.get(w, rk),
                                        )
                                    } {
                                        refreshed_vals.push(cur_val);
                                    } else {
                                        structure_intact = false;
                                        break;
                                    }
                                }
                            }
                            if structure_intact {
                                // Refresh every candidate's cached value from the locked map so
                                // in-place value updates to other candidates during `eq` are
                                // observed instead of returning stale snapshotted values.
                                for ((_, _, rv), fresh_val) in
                                    candidates.iter().zip(refreshed_vals.iter().copied())
                                {
                                    pool.set(w, *rv, fresh_val);
                                }
                                let fresh_matched = matched.then(|| refreshed_vals[*cand_idx]);
                                unsafe { unlock_container(obj) };
                                w.pop_roots_to(tmark);
                                *snapshot_epoch = fresh_epoch;
                                if let Some(fresh_val) = fresh_matched {
                                    return self.finish_read_outcome(w, pool, Some(fresh_val));
                                }
                            } else {
                                unsafe { unlock_container(obj) };
                                w.pop_roots_to(tmark);
                                let next_retries = *retries + 1;
                                if next_retries > MAX_MAP_HOOK_RETRIES {
                                    w.throw_panic(RtPanic::UserPanic(
                                        "Map mutated concurrently or recursively during key equality comparison",
                                    ));
                                    return DriverStep::Done(match self.kind {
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
                        }
                        if matched {
                            let found_val = pool.get(w, candidates[*cand_idx].2);
                            return self.finish_read_outcome(w, pool, Some(found_val));
                        }
                        *cand_idx += 1;
                        if *cand_idx >= candidates.len() {
                            return self.finish_read_outcome(w, pool, None);
                        }
                        let ck = candidates[*cand_idx].1;
                        *eq = EqDriver::new(ck, self.r_key);
                    }
                },
                MapOpPhase::MutCandidates {
                    hash,
                    retries,
                    saved_epoch,
                    saved_len,
                    saved_used,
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
                        let mut probe_res = if matched {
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
                        let Some(mut probe_res) = probe_res.take() else {
                            continue;
                        };
                        let matched_cand_idx = matched.then_some(*cand_idx);
                        let (hash, retries, saved_epoch, saved_len, saved_used) =
                            (*hash, *retries, *saved_epoch, *saved_len, *saved_used);
                        let tmark = w.root_mark();
                        let v_map = pool.get(w, self.r_map);
                        let tr_map = w.push_root(v_map);
                        let obj = unsafe { lock_container_rooted::<MapObject>(w, tr_map) };
                        let structure_intact = if unsafe { (*obj).epoch.load(Ordering::Relaxed) }
                            == saved_epoch
                        {
                            true
                        } else {
                            // Epoch bumped during `eq`: re-probe under the lock and accept ONLY
                            // if the map's key structure and candidate chain are unchanged, using
                            // the freshly probed bucket / insert slot so a concurrent rehash or
                            // index build can never leave a stale bucket index.
                            let (fresh_cands, fresh_fib, _, fresh_len, fresh_used) =
                                unsafe { map_collect_locked_candidates(obj, hash) };
                            let same_chain = fresh_len == saved_len
                                && fresh_used == saved_used
                                && fresh_cands.len() == candidates.len()
                                && fresh_cands.iter().zip(candidates.iter()).all(
                                    |(&(f_ei, _, f_key), &(s_ei, _, s_rk))| {
                                        let s_key = pool.get(w, s_rk);
                                        f_ei == s_ei
                                            && f_key.header() == s_key.header()
                                            && value_raw_payload(f_key) == value_raw_payload(s_key)
                                    },
                                );
                            if same_chain {
                                probe_res = match matched_cand_idx {
                                    Some(mi) => Ok((fresh_cands[mi].0, fresh_cands[mi].1)),
                                    None => Err(fresh_fib),
                                };
                            }
                            same_chain
                        };
                        if !structure_intact {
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
}

// ============================================================================
// Driver: JsonDecodeDriver (`baml.json.decode` / `baml.json.to` / `cli_entry`)
// ============================================================================

struct DecodeTask {
    node: JsonNode,
    ty: OwnedJsonTy,
    type_args: Vec<RealizedTy<TypeHead>>,
    skip_top_custom_hook: bool,
}

enum DecodeFrame {
    Class {
        class: ThinPtr<ClassObject>,
        r_inst: usize,
        obj_entries: Vec<(String, JsonNode)>,
        field_idx: usize,
        cur_field_slot: usize,
        cur_lookup_name: String,
        child_type_args: Vec<RealizedTy<TypeHead>>,
    },
    Array {
        r_arr: usize,
        items: std::vec::IntoIter<JsonNode>,
        cur_idx: usize,
        elem_ty: OwnedJsonTy,
        type_args: Vec<RealizedTy<TypeHead>>,
    },
    Map {
        r_map: usize,
        entries: std::vec::IntoIter<(String, JsonNode)>,
        cur_key_str: String,
        cur_r_key: usize,
        key_ty: OwnedJsonTy,
        val_ty: OwnedJsonTy,
        type_args: Vec<RealizedTy<TypeHead>>,
    },
    Tuple {
        elem_roots: Vec<usize>,
        items: std::vec::IntoIter<JsonNode>,
        elem_tys: Vec<OwnedJsonTy>,
        cur_idx: usize,
        type_args: Vec<RealizedTy<TypeHead>>,
    },
    AfterFromJsonHook,
    /// Inserts into the map of the frame below, whose key has a custom `Equals`.
    MapInsert(MapOpDriver),
    FormatHookException(HookExceptionFormatter),
}

struct JsonDecodeDriver {
    aliased: bool,
    frames: Vec<DecodeFrame>,
    pending_task: Option<DecodeTask>,
    pending_res: Option<Result<usize, DecodeErr>>,
}

impl JsonDecodeDriver {
    fn container_depth(&self) -> usize {
        self.frames
            .iter()
            .filter(|f| {
                matches!(
                    f,
                    DecodeFrame::Class { .. }
                        | DecodeFrame::Array { .. }
                        | DecodeFrame::Map { .. }
                        | DecodeFrame::Tuple { .. }
                )
            })
            .count()
    }
    fn new(node: JsonNode, ty: OwnedJsonTy, opts: JsonReadOpts) -> Self {
        Self {
            aliased: opts.aliased,
            frames: Vec::new(),
            pending_task: Some(DecodeTask {
                node,
                ty,
                type_args: Vec::new(),
                skip_top_custom_hook: opts.skip_top_custom_hook,
            }),
            pending_res: None,
        }
    }

    /// Runs the [`DecodeFrame::MapInsert`] on top. `None` once it is popped, with
    /// `pending_res` set if the insertion failed.
    fn step_map_insert(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> Option<DriverStep<Value>> {
        let Some(DecodeFrame::MapInsert(op)) = self.frames.last_mut() else {
            unreachable!("the caller matched on this frame");
        };
        // An exception here comes from the key's own `hash` or `eq`.
        if !w.has_exception()
            && let DriverStep::Call(call) = op.step(w, pool, hook_ret)
        {
            return Some(DriverStep::Call(call));
        }
        self.frames.pop();
        let (exc, ctx) = w.take_exception()?;
        match HookExceptionFormatter::start_caught(w, pool, exc, ctx, "map key insertion failed") {
            HookFormatStart::Cancelled => Some(DriverStep::Done(Value::NULL)),
            HookFormatStart::Ready(msg) => {
                self.pending_res = Some(Err(DecodeErr::new(msg)));
                None
            }
            HookFormatStart::NeedCall(call, fmt) => {
                self.frames.push(DecodeFrame::FormatHookException(fmt));
                Some(DriverStep::Call(call))
            }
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
                Some(DecodeFrame::MapInsert(_)) => {
                    if let Some(step) = self.step_map_insert(w, pool, Some(ret)) {
                        return step;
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
                        let set = unsafe { map_set_fast(w, cur_map, cur_key, cur_val) };
                        if set.is_err() && !w.has_exception() {
                            let op = MapOpDriver::new(
                                MapOpKind::SetReturningPrev,
                                *r_map,
                                *cur_r_key,
                                r_val,
                            );
                            self.frames.push(DecodeFrame::MapInsert(op));
                            if let Some(step) = self.step_map_insert(w, pool, None) {
                                return step;
                            }
                            continue;
                        }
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
                    (
                        DecodeFrame::AfterFromJsonHook
                        | DecodeFrame::MapInsert(_)
                        | DecodeFrame::FormatHookException(_),
                        _,
                    ) => {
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
            let aliased = self.aliased;
            match top {
                DecodeFrame::Class {
                    class,
                    r_inst,
                    obj_entries,
                    field_idx,
                    cur_field_slot,
                    cur_lookup_name,
                    child_type_args,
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
                        let field_jty = JsonTy::Template(&field.ty);
                        if field.attrs.json_flatten {
                            let claimed: Vec<&str> = fields
                                .iter()
                                .filter(|f| !(f.attrs.json_flatten || (aliased && f.attrs.skip)))
                                .map(|f| field_json_key(f, aliased))
                                .collect();
                            let unclaimed: Vec<(String, JsonNode)> = obj_entries
                                .iter()
                                .filter(|(k, _)| !claimed.contains(&k.as_str()))
                                .cloned()
                                .collect();
                            let flat_map = JsonNode::Object(unclaimed).to_baml_json(w);
                            let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                            w.heap().store_slot(
                                w.no_gc(),
                                unsafe { &*instance_slots_ptr(cur_raw).add(type_args_count + i) },
                                flat_map,
                            );
                            continue;
                        }
                        if aliased && field.attrs.skip {
                            let realized_fty = realize_json_ty(w, field_jty, child_type_args);
                            let mut within = Vec::new();
                            let Some(empty_val) = empty_value_for_ty(w, &realized_fty, &mut within)
                            else {
                                let cls_head = unsafe {
                                    TypeHead::new(
                                        *cls_ref.type_tag(),
                                        class.cast::<bex2_heap_types::Object>(),
                                    )
                                };
                                missing_err = Some(
                                    DecodeErr::new(format!(
                                        "field `{}.{}` is `@sap.Skip`, so JSON leaves it out, and its type has no empty value to hold",
                                        baml_type::HeadDisplay::head_display_name(&cls_head),
                                        &*field.name
                                    ))
                                    .prepend_field(&field.name),
                                );
                                break;
                            };
                            let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                            w.heap().store_slot(
                                w.no_gc(),
                                unsafe { &*instance_slots_ptr(cur_raw).add(type_args_count + i) },
                                empty_val,
                            );
                            continue;
                        }
                        let lookup_name = field_json_key(field, aliased);
                        if let Some(field_node) = JsonNode::object_take(obj_entries, lookup_name) {
                            *cur_field_slot = i;
                            *cur_lookup_name = lookup_name.to_string();
                            self.pending_task = Some(DecodeTask {
                                node: field_node,
                                ty: OwnedJsonTy::Template(field.ty.clone()),
                                type_args: child_type_args.clone(),
                                skip_top_custom_hook: false,
                            });
                            queued = true;
                            break;
                        } else if ty_accepts_null(w, field_jty, child_type_args) {
                            let cur_raw = value_as_raw_ptr(pool.get(w, *r_inst));
                            w.heap().store_slot(
                                w.no_gc(),
                                unsafe { &*instance_slots_ptr(cur_raw).add(type_args_count + i) },
                                Value::NULL,
                            );
                        } else {
                            missing_err = Some(DecodeErr::new(format!(
                                "missing required field `{lookup_name}`"
                            )));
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
                } => {
                    if let Some(item) = items.next() {
                        *cur_idx += 1;
                        self.pending_task = Some(DecodeTask {
                            node: item,
                            ty: elem_ty.clone(),
                            type_args: type_args.clone(),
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
                } => {
                    if let Some((k, v)) = entries.next() {
                        let kv = match unsafe {
                            parse_json_map_key(w, &k, key_ty.as_borrowed(), type_args, aliased)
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
                } => {
                    if let Some(item) = items.next() {
                        let i = *cur_idx;
                        *cur_idx += 1;
                        self.pending_task = Some(DecodeTask {
                            node: item,
                            ty: elem_tys[i].clone(),
                            type_args: type_args.clone(),
                            skip_top_custom_hook: false,
                        });
                    } else {
                        let borrowed_tys: Vec<JsonTy<'_>> =
                            elem_tys.iter().map(OwnedJsonTy::as_borrowed).collect();
                        let tup = alloc_typed_tuple_from_roots(
                            w,
                            elem_roots,
                            &borrowed_tys,
                            type_args,
                            |w, r| pool.get(w, r),
                        );
                        let r_tup = pool.push(w, tup);
                        self.frames.pop();
                        self.pending_res = Some(Ok(r_tup));
                    }
                }
                DecodeFrame::AfterFromJsonHook
                | DecodeFrame::MapInsert(_)
                | DecodeFrame::FormatHookException(_) => {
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
            mut type_args,
            skip_top_custom_hook,
        } = task;

        // Resolve `TypeArgRef` before fast-path or container dispatch.
        let eff_ty = match ty {
            OwnedJsonTy::Template(TyTemplate::TypeArgRef(idx)) => {
                let resolved = type_args
                    .get(idx as usize)
                    .cloned()
                    .map_or(OwnedJsonTy::Dynamic, OwnedJsonTy::Realized);
                type_args.clear();
                resolved
            }
            other => other,
        };

        let opts = JsonReadOpts {
            aliased: self.aliased,
            skip_top_custom_hook,
            structural_only: false,
        };

        // Delegate all primitives, enums, literals, and non-hooked subtrees to `parse_json_node_depth_fast`.
        match unsafe {
            parse_json_node_depth_fast(
                w,
                &node,
                eff_ty.as_borrowed(),
                &type_args,
                self.container_depth(),
                opts,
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

        // Only compound/hooked types (Class, Enum, List, Map, Tuple, Union, TypeAlias) can return `NeedsResumable`.
        match eff_ty {
            OwnedJsonTy::Realized(RealizedTy::Enum(head))
            | OwnedJsonTy::Template(TyTemplate::Enum(head)) => {
                let en = unsafe { head.declaration().cast::<bex2_heap_types::EnumObject>() };
                let Some(from_json_fn) = (unsafe { resolve_custom_enum_from_json_hook(w, en) })
                else {
                    unreachable!(
                        "parse_json_node_depth_fast only returns NeedsResumable for hooked enums"
                    );
                };
                let json_val = node.to_baml_json(w);
                let r_json = pool.push(w, json_val);
                self.frames.push(DecodeFrame::AfterFromJsonHook);
                Some(HookCall {
                    fn_ptr: from_json_fn,
                    arg_roots: [Some(r_json), None],
                    argc: 1,
                    type_args_root: None,
                    type_arg_count: 0,
                })
            }
            OwnedJsonTy::Realized(RealizedTy::Class(head, args)) => {
                let class = unsafe { head.declaration().cast::<ClassObject>() };
                self.start_class(w, pool, node, class, args.into_vec(), skip_top_custom_hook)
            }
            OwnedJsonTy::Template(TyTemplate::Class(head, args)) => {
                let class = unsafe { head.declaration().cast::<ClassObject>() };
                let child_args: Vec<RealizedTy<TypeHead>> = args
                    .iter()
                    .map(|a| realize_json_ty(w, JsonTy::Template(a), &type_args))
                    .collect();
                self.start_class(w, pool, node, class, child_args, skip_top_custom_hook)
            }
            OwnedJsonTy::Realized(RealizedTy::TypeAlias(head))
            | OwnedJsonTy::Template(TyTemplate::TypeAlias(head)) => {
                if json_alias_head(w).is_some_and(|jh| jh == head) {
                    let v = node.to_baml_json(w);
                    self.pending_res = Some(Ok(pool.push(w, v)));
                    return None;
                }
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                self.pending_task = Some(DecodeTask {
                    node,
                    ty: OwnedJsonTy::Realized(alias.definition.clone()),
                    type_args: Vec::new(),
                    skip_top_custom_hook,
                });
                None
            }
            OwnedJsonTy::Realized(RealizedTy::List(elem)) => {
                self.start_array(w, pool, node, OwnedJsonTy::Realized(*elem), type_args);
                None
            }
            OwnedJsonTy::Template(TyTemplate::List(elem)) => {
                self.start_array(w, pool, node, OwnedJsonTy::Template(*elem), type_args);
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
                );
                None
            }
            OwnedJsonTy::Realized(RealizedTy::Tuple(elems)) => {
                let elem_tys = elems.into_iter().map(OwnedJsonTy::Realized).collect();
                self.start_tuple(node, elem_tys, type_args);
                None
            }
            OwnedJsonTy::Template(TyTemplate::Tuple(elems)) => {
                let elem_tys = elems.into_iter().map(OwnedJsonTy::Template).collect();
                self.start_tuple(node, elem_tys, type_args);
                None
            }
            OwnedJsonTy::Realized(RealizedTy::Union(members)) => {
                let ms = members.into_iter().map(OwnedJsonTy::Realized).collect();
                self.start_union(w, pool, node, ms, type_args);
                None
            }
            OwnedJsonTy::Template(TyTemplate::Union(members)) => {
                let ms = members.into_iter().map(OwnedJsonTy::Template).collect();
                self.start_union(w, pool, node, ms, type_args);
                None
            }
            _ => unreachable!("parse_json_node_depth_fast handles all leaf/unsupported types"),
        }
    }

    fn start_class(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        node: JsonNode,
        class: ThinPtr<ClassObject>,
        child_type_args: Vec<RealizedTy<TypeHead>>,
        skip_top_custom_hook: bool,
    ) -> Option<HookCall> {
        let cls_ref = unsafe { class.as_ref() };
        if !skip_top_custom_hook
            && let Some((from_json_fn, realized_frame)) =
                unsafe { resolve_custom_from_json_hook(w, class, &child_type_args) }
        {
            let json_val = node.to_baml_json(w);
            let r_json = pool.push(w, json_val);
            let type_arg_count = realized_frame.len();
            let type_args_root = if type_arg_count > 0 {
                let ta_mark = w.root_mark();
                for ty in &realized_frame {
                    let tv = if let Some(sp) = sentinel_type_ptr_for_realized(w.sentinels(), ty) {
                        unsafe {
                            Value::object(
                                bex2_abi::TAG_OBJ_TYPE,
                                sp.cast::<bex2_heap_types::Object>(),
                            )
                        }
                    } else {
                        let ptr = w.alloc_type(None, ty.clone());
                        unsafe {
                            Value::object(
                                bex2_abi::TAG_OBJ_TYPE,
                                ptr.cast::<bex2_heap_types::Object>(),
                            )
                        }
                    };
                    w.push_root(tv);
                }
                let ty_ty = w.sentinels().type_type;
                let ta_arr = w.alloc_array_val(type_arg_count, ty_ty);
                let r_ta_local = w.push_root(ta_arr);
                for i in 0..type_arg_count {
                    let tv = w.get_root(ta_mark + i);
                    unsafe { array_push(w, w.get_root(r_ta_local), tv) };
                }
                let final_ta = w.get_root(r_ta_local);
                w.pop_roots_to(ta_mark);
                Some(pool.push(w, final_ta))
            } else {
                None
            };
            self.frames.push(DecodeFrame::AfterFromJsonHook);
            return Some(HookCall {
                fn_ptr: from_json_fn,
                arg_roots: [Some(r_json), None],
                argc: 1,
                type_args_root,
                type_arg_count,
            });
        }
        let Some(obj_entries) = node.into_object() else {
            unreachable!("parse_json_node_depth_fast validated non-RUST class object shape");
        };
        let inst = unsafe { w.alloc_instance_val(class) };
        let r_inst = pool.push(w, inst);
        let ta_count = usize::from(*cls_ref.type_args());
        if ta_count > 0 {
            let mark = w.root_mark();
            let live_inst = pool.get(w, r_inst);
            let r_tmp = w.push_root(live_inst);
            store_class_type_args(w, r_tmp, ta_count, &child_type_args);
            w.pop_roots_to(mark);
        }
        self.frames.push(DecodeFrame::Class {
            class,
            r_inst,
            obj_entries,
            field_idx: 0,
            cur_field_slot: 0,
            cur_lookup_name: String::new(),
            child_type_args,
        });
        None
    }

    fn start_array(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        node: JsonNode,
        elem_ty: OwnedJsonTy,
        type_args: Vec<RealizedTy<TypeHead>>,
    ) {
        let Some(items) = node.into_array() else {
            unreachable!("parse_json_node_depth_fast validated JSON array");
        };
        let elem_ty_ptr = realize_json_ty_to_type_ptr(w, elem_ty.as_borrowed(), &type_args);
        let arr = w.alloc_array_val(items.len(), elem_ty_ptr);
        self.frames.push(DecodeFrame::Array {
            r_arr: pool.push(w, arr),
            items: items.into_iter(),
            cur_idx: 0,
            elem_ty,
            type_args,
        });
    }

    fn start_map(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        node: JsonNode,
        key_ty: OwnedJsonTy,
        val_ty: OwnedJsonTy,
        type_args: Vec<RealizedTy<TypeHead>>,
    ) {
        if let Err(err) = check_map_key_type_decodable(w, key_ty.as_borrowed(), &type_args) {
            self.pending_res = Some(Err(err));
            return;
        }
        let Some(entries) = node.into_object() else {
            unreachable!("parse_json_node_depth_fast validated JSON object for map");
        };
        let map = alloc_typed_map(
            w,
            entries.len(),
            key_ty.as_borrowed(),
            val_ty.as_borrowed(),
            &type_args,
        );
        self.frames.push(DecodeFrame::Map {
            r_map: pool.push(w, map),
            entries: entries.into_iter(),
            cur_key_str: String::new(),
            cur_r_key: 0,
            key_ty,
            val_ty,
            type_args,
        });
    }

    fn start_tuple(
        &mut self,
        node: JsonNode,
        elem_tys: Vec<OwnedJsonTy>,
        type_args: Vec<RealizedTy<TypeHead>>,
    ) {
        let Some(items) = node.into_array() else {
            unreachable!("parse_json_node_depth_fast validated JSON array for tuple");
        };
        self.frames.push(DecodeFrame::Tuple {
            elem_roots: Vec::with_capacity(elem_tys.len()),
            items: items.into_iter(),
            elem_tys,
            cur_idx: 0,
            type_args,
        });
    }

    fn start_union(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        node: JsonNode,
        members: Vec<OwnedJsonTy>,
        type_args: Vec<RealizedTy<TypeHead>>,
    ) {
        if node.is_null()
            && members
                .iter()
                .any(|m| ty_accepts_null(w, m.as_borrowed(), &type_args))
        {
            self.pending_res = Some(Ok(pool.push(w, Value::NULL)));
            return;
        }
        let non_null: Vec<OwnedJsonTy> = members
            .iter()
            .filter(|m| !ty_is_null(m.as_borrowed(), &type_args))
            .cloned()
            .collect();
        if non_null.len() == 1 && non_null.len() < members.len() {
            self.pending_task = Some(DecodeTask {
                node,
                ty: non_null.into_iter().next().unwrap(),
                type_args,
                skip_top_custom_hook: false,
            });
            return;
        }
        let borrowed_members: Vec<JsonTy<'_>> =
            members.iter().map(OwnedJsonTy::as_borrowed).collect();
        if let Some(tagged_res) =
            select_tagged_union_member(w, &node, &borrowed_members, &type_args, self.aliased)
        {
            match tagged_res {
                Ok(chosen_ty) => {
                    self.pending_task = Some(DecodeTask {
                        node,
                        ty: OwnedJsonTy::Realized(chosen_ty),
                        type_args: Vec::new(),
                        skip_top_custom_hook: false,
                    });
                }
                Err(err) => {
                    self.pending_res = Some(Err(err));
                }
            }
            return;
        }
        match unsafe {
            select_union_member_structurally(
                w,
                &node,
                &borrowed_members,
                &type_args,
                self.container_depth(),
                self.aliased,
            )
        } {
            Ok((chosen_idx, _)) => {
                self.pending_task = Some(DecodeTask {
                    node,
                    ty: members.into_iter().nth(chosen_idx).unwrap(),
                    type_args,
                    skip_top_custom_hook: false,
                });
            }
            Err(err) => {
                self.pending_res = Some(Err(err));
            }
        }
    }
}

// ============================================================================
// Driver: JsonEncodeDriver (`baml.json.stringify` / `baml.json.from` / `to_json_default`)
// ============================================================================

enum EncodeOutput {
    Text(String),
    /// A BAML `json` value, built by the function given (always
    /// [`JsonNode::to_baml_json`]). Passing it from `baml_rt_json_from_start`
    /// keeps the map construction it needs out of binaries that only stringify.
    JsonValue(fn(&JsonNode, &mut OSWorker) -> Value),
}

#[derive(Clone, Copy)]
struct EncodeTask {
    r_val: usize,
    opts: JsonWriteOpts,
}

enum EncodeFrame {
    Array {
        r_arr: usize,
        idx: usize,
        child_opts: JsonWriteOpts,
        out: Vec<JsonNode>,
    },
    Tuple {
        r_tup: usize,
        idx: usize,
        len: usize,
        child_opts: JsonWriteOpts,
        out: Vec<JsonNode>,
    },
    Map {
        entries: Vec<(usize, usize)>,
        idx: usize,
        cur_key: String,
        seen_keys: HashSet<String>,
        child_opts: JsonWriteOpts,
        out: Vec<(String, JsonNode)>,
    },
    Instance {
        entries: Vec<(String, usize, bool)>,
        idx: usize,
        cur_key: String,
        cur_is_flat: bool,
        child_opts: JsonWriteOpts,
        out: Vec<(String, JsonNode)>,
    },
    AfterToJsonHook,
    FormatHookException(HookExceptionFormatter),
}

struct JsonEncodeDriver {
    output: EncodeOutput,
    frames: Vec<EncodeFrame>,
    active: Vec<usize>,
    pending_task: Option<EncodeTask>,
    pending_res: Option<Result<JsonNode, SerializeErr>>,
}

impl JsonEncodeDriver {
    fn new(r_val: usize, opts: JsonWriteOpts, output: EncodeOutput) -> Self {
        Self {
            output,
            frames: Vec::new(),
            active: Vec::new(),
            pending_task: Some(EncodeTask { r_val, opts }),
            pending_res: None,
        }
    }

    fn pop_frame(&mut self) {
        if let Some(frame) = self.frames.pop()
            && matches!(
                frame,
                EncodeFrame::Array { .. }
                    | EncodeFrame::Tuple { .. }
                    | EncodeFrame::Map { .. }
                    | EncodeFrame::Instance { .. }
            )
        {
            self.active.pop();
        }
    }

    fn is_active(&self, w: &OSWorker, pool: &RootPool, raw: *mut u8) -> bool {
        self.active
            .iter()
            .any(|&r| value_as_raw_ptr(pool.get(w, r)) == raw)
    }

    fn finish_root(
        &self,
        w: &mut OSWorker,
        res: Result<JsonNode, SerializeErr>,
    ) -> DriverStep<Value> {
        match res {
            Ok(node) => match &self.output {
                EncodeOutput::Text(indent) => match node.write_json_text(indent) {
                    Ok(s) => DriverStep::Done(w.alloc_string_val(&s)),
                    Err(err) => {
                        throw_json_serialization_error(w, &err);
                        DriverStep::Done(Value::NULL)
                    }
                },
                EncodeOutput::JsonValue(to_value) => DriverStep::Done(to_value(&node, w)),
            },
            Err(err) => {
                throw_json_serialization_error(w, &err);
                DriverStep::Done(Value::NULL)
            }
        }
    }

    fn run_fast_encode(
        &self,
        w: &mut OSWorker,
        pool: &RootPool,
        val: Value,
        opts: JsonWriteOpts,
    ) -> Result<JsonNode, FastSerializeErr> {
        let tmark = w.root_mark();
        let active_roots = pool.push_active_roots(w, &self.active);
        let res = unsafe { value_to_json_node_with_active_fast(w, val, &active_roots, opts) };
        w.pop_roots_to(tmark);
        res
    }

    fn start_task(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        task: EncodeTask,
    ) -> Option<HookCall> {
        let val = pool.get(w, task.r_val);
        match self.run_fast_encode(w, pool, val, task.opts) {
            Ok(node) => {
                self.pending_res = Some(Ok(node));
                return None;
            }
            Err(FastSerializeErr::Serialize(e)) => {
                self.pending_res = Some(Err(e));
                return None;
            }
            Err(FastSerializeErr::NeedsResumable) => {}
        }

        // Only Cell / Array / Tuple / Map / Instance can return `NeedsResumable`.
        let val = pool.get(w, task.r_val);
        let child_opts = JsonWriteOpts {
            aliased: task.opts.aliased,
            omit_nulls: task.opts.omit_nulls,
            skip_top_custom_hook: false,
            reject_non_finite: task.opts.reject_non_finite,
        };
        match unsafe { value_layout(val) } {
            Some(ObjectLayout::Cell) => {
                let inner = unsafe {
                    (*value_as_raw_ptr(val).cast::<CellObject>())
                        .value
                        .get_relaxed()
                };
                self.pending_task = Some(EncodeTask {
                    r_val: pool.push(w, inner),
                    opts: task.opts,
                });
            }
            Some(ObjectLayout::Array) => {
                let raw = value_as_raw_ptr(val);
                if self.is_active(w, pool, raw) {
                    self.pending_res = Some(Err(SerializeErr::new(
                        "cycle",
                        "cyclic array in JSON serialization",
                    )));
                    return None;
                }
                self.active.push(task.r_val);
                self.frames.push(EncodeFrame::Array {
                    r_arr: task.r_val,
                    idx: 0,
                    child_opts,
                    out: Vec::new(),
                });
            }
            Some(ObjectLayout::Tuple) => {
                let raw = value_as_raw_ptr(val);
                if self.is_active(w, pool, raw) {
                    self.pending_res = Some(Err(SerializeErr::new(
                        "cycle",
                        "cyclic tuple in JSON serialization",
                    )));
                    return None;
                }
                let tup = unsafe {
                    ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let len = unsafe { *tup.as_ref().len() } as usize;
                self.active.push(task.r_val);
                self.frames.push(EncodeFrame::Tuple {
                    r_tup: task.r_val,
                    idx: 0,
                    len,
                    child_opts,
                    out: Vec::with_capacity(len),
                });
            }
            Some(ObjectLayout::Map) => {
                let raw = value_as_raw_ptr(val);
                if self.is_active(w, pool, raw) {
                    self.pending_res = Some(Err(SerializeErr::new(
                        "cycle",
                        "cyclic map in JSON serialization",
                    )));
                    return None;
                }
                if let Err(err) = check_map_key_type_serializable(w, raw.cast::<MapObject>()) {
                    self.pending_res = Some(Err(err));
                    return None;
                }
                let entries = pool.push_map_entries_snapshot(w, val);
                let cap = entries.len();
                self.active.push(task.r_val);
                self.frames.push(EncodeFrame::Map {
                    entries,
                    idx: 0,
                    cur_key: String::new(),
                    seen_keys: HashSet::with_capacity(cap),
                    child_opts,
                    out: Vec::with_capacity(cap),
                });
            }
            Some(ObjectLayout::Instance) => {
                let raw = value_as_raw_ptr(val);
                if self.is_active(w, pool, raw) {
                    self.pending_res = Some(Err(SerializeErr::new(
                        "cycle",
                        "cyclic class instance in JSON serialization",
                    )));
                    return None;
                }
                let inst = unsafe {
                    ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let class = unsafe { *inst.as_ref().class() };
                let cls_ref = unsafe { class.as_ref() };
                if !task.opts.skip_top_custom_hook
                    && let Some(call) = unsafe {
                        resolve_instance_hook_call(
                            w,
                            pool,
                            cls_ref,
                            task.r_val,
                            HookKind::ToJson,
                            None,
                        )
                    }
                {
                    self.frames.push(EncodeFrame::AfterToJsonHook);
                    return Some(call);
                }
                let type_args = usize::from(*cls_ref.type_args());
                let fields_meta = cls_ref.fields();
                if let Some(fb_idx) = fields_meta.iter().position(|f| f.attrs.json_fallback) {
                    let raw_fv =
                        unsafe { (*instance_slots_ptr(raw).add(type_args + fb_idx)).get_relaxed() };
                    let fb_val = unwrap_cells(raw_fv).unwrap_or(raw_fv);
                    self.pending_task = Some(EncodeTask {
                        r_val: pool.push(w, fb_val),
                        opts: child_opts,
                    });
                    return None;
                }
                let tmark = w.root_mark();
                let inst_val = pool.get(w, task.r_val);
                let r_inst = w.push_root(inst_val);
                let rooted_field_slots =
                    match unsafe { collect_instance_encode_fields_rooted(w, r_inst, task.opts) } {
                        Ok(e) => e,
                        Err(err) => {
                            w.pop_roots_to(tmark);
                            self.pending_res = Some(Err(err));
                            return None;
                        }
                    };
                let mut rooted_entries = Vec::with_capacity(rooted_field_slots.len());
                for (k, r_v, is_flat) in rooted_field_slots {
                    let pool_slot = pool.push(w, w.get_root(r_v));
                    rooted_entries.push((k, pool_slot, is_flat));
                }
                w.pop_roots_to(tmark);
                self.active.push(task.r_val);
                self.frames.push(EncodeFrame::Instance {
                    entries: rooted_entries,
                    idx: 0,
                    cur_key: String::new(),
                    cur_is_flat: false,
                    child_opts,
                    out: Vec::new(),
                });
            }
            Some(ObjectLayout::RustInstance) => {
                let cls_ref = unsafe { instance_class_ref(val).unwrap_unchecked() };
                if !task.opts.skip_top_custom_hook
                    && let Some(call) = unsafe {
                        resolve_instance_hook_call(
                            w,
                            pool,
                            cls_ref,
                            task.r_val,
                            HookKind::ToJson,
                            None,
                        )
                    }
                {
                    self.frames.push(EncodeFrame::AfterToJsonHook);
                    return Some(call);
                }
                let cname = cls_ref.name().to_string();
                self.pending_res = Some(Err(SerializeErr::new(
                    "unserializable",
                    format!("cannot serialize native class `{cname}` to JSON"),
                )));
            }
            Some(ObjectLayout::EnumVariant) => {
                let call =
                    unsafe { resolve_enum_hook_call(w, pool, task.r_val, HookKind::ToJson, None) };
                self.frames.push(EncodeFrame::AfterToJsonHook);
                return Some(
                    call.expect("value_to_json_node_depth_fast handles non-hooked EnumVariant"),
                );
            }
            _ => unreachable!("value_to_json_node_depth_fast handles all other layouts"),
        }
        None
    }

    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        if let Some(ret) = hook_ret {
            match self.frames.last_mut() {
                Some(EncodeFrame::AfterToJsonHook) => {
                    self.pop_frame();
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
                                self.frames.push(EncodeFrame::FormatHookException(fmt));
                                return DriverStep::Call(c);
                            }
                        }
                    } else {
                        // A custom `ToJson` method owns its whole subtree: outer
                        // `naming` and `omit_nulls` do not reach inside it, while
                        // `stringify` still rejects non-finite floats.
                        self.pending_task = Some(EncodeTask {
                            r_val: pool.push(w, ret),
                            opts: JsonWriteOpts {
                                reject_non_finite: matches!(self.output, EncodeOutput::Text(_)),
                                ..JsonWriteOpts::default()
                            },
                        });
                    }
                }
                Some(EncodeFrame::FormatHookException(fmt)) => match fmt.resume(w, pool, ret) {
                    HookFormatResume::Cancelled => return DriverStep::Done(Value::NULL),
                    HookFormatResume::NeedCall(c) => return DriverStep::Call(c),
                    HookFormatResume::Ready(msg) => {
                        self.pop_frame();
                        self.pending_res = Some(Err(SerializeErr::new("unserializable", msg)));
                    }
                },
                _ => return DriverStep::Done(Value::NULL),
            }
        }

        loop {
            if let Some(res) = self.pending_res.take() {
                let Some(top) = self.frames.last_mut() else {
                    return self.finish_root(w, res);
                };
                match (top, res) {
                    (EncodeFrame::Array { out, .. }, Ok(jv)) => out.push(jv),
                    (EncodeFrame::Array { idx, .. }, Err(e)) => {
                        let i = idx.saturating_sub(1);
                        self.pop_frame();
                        self.pending_res = Some(Err(e.prepend_index(i)));
                        continue;
                    }
                    (EncodeFrame::Tuple { out, .. }, Ok(jv)) => out.push(jv),
                    (EncodeFrame::Tuple { idx, .. }, Err(e)) => {
                        let i = idx.saturating_sub(1);
                        self.pop_frame();
                        self.pending_res = Some(Err(e.prepend_index(i)));
                        continue;
                    }
                    (EncodeFrame::Map { cur_key, out, .. }, Ok(jv)) => {
                        out.push((std::mem::take(cur_key), jv));
                    }
                    (EncodeFrame::Map { cur_key, .. }, Err(e)) => {
                        let k = std::mem::take(cur_key);
                        self.pop_frame();
                        self.pending_res = Some(Err(e.prepend_key(&k)));
                        continue;
                    }
                    (EncodeFrame::Instance { cur_key, out, .. }, Ok(jv)) => {
                        out.push((std::mem::take(cur_key), jv));
                    }
                    (
                        EncodeFrame::Instance {
                            cur_key,
                            cur_is_flat,
                            ..
                        },
                        Err(e),
                    ) => {
                        let k = std::mem::take(cur_key);
                        let is_flat = *cur_is_flat;
                        self.pop_frame();
                        self.pending_res = Some(Err(if is_flat {
                            e.prepend_key(&k)
                        } else {
                            e.prepend_field(&k)
                        }));
                        continue;
                    }
                    (EncodeFrame::AfterToJsonHook | EncodeFrame::FormatHookException(_), _) => {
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
                EncodeFrame::Array {
                    r_arr,
                    idx,
                    child_opts,
                    out,
                } => {
                    let cur_arr = value_as_raw_ptr(pool.get(w, *r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if *idx >= cur_len {
                        let arr = JsonNode::Array(std::mem::take(out));
                        self.pop_frame();
                        self.pending_res = Some(Ok(arr));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let data =
                            unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                        let elem = unsafe { (*data.add(i)).get_relaxed() };
                        self.pending_task = Some(EncodeTask {
                            r_val: pool.push(w, elem),
                            opts: *child_opts,
                        });
                    }
                }
                EncodeFrame::Tuple {
                    r_tup,
                    idx,
                    len,
                    child_opts,
                    out,
                } => {
                    if *idx >= *len {
                        let arr = JsonNode::Array(std::mem::take(out));
                        self.pop_frame();
                        self.pending_res = Some(Ok(arr));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        let cur_raw = value_as_raw_ptr(pool.get(w, *r_tup));
                        let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                        self.pending_task = Some(EncodeTask {
                            r_val: pool.push(w, elem),
                            opts: *child_opts,
                        });
                    }
                }
                EncodeFrame::Map {
                    entries,
                    idx,
                    cur_key,
                    seen_keys,
                    child_opts,
                    out,
                } => {
                    if *idx >= entries.len() {
                        let obj = JsonNode::Object(std::mem::take(out));
                        self.pop_frame();
                        self.pending_res = Some(Ok(obj));
                    } else {
                        let (r_ek, r_ev) = entries[*idx];
                        *idx += 1;
                        let ek_now = pool.get(w, r_ek);
                        match unsafe { encode_map_key_str(ek_now, child_opts.aliased) } {
                            Ok(k_str) => {
                                if !seen_keys.insert(k_str.clone()) {
                                    self.pop_frame();
                                    self.pending_res = Some(Err(SerializeErr::new(
                                        "map_key",
                                        format!(
                                            "duplicate JSON object key `{k_str}` after key conversion"
                                        ),
                                    )));
                                    continue;
                                }
                                *cur_key = k_str;
                                self.pending_task = Some(EncodeTask {
                                    r_val: r_ev,
                                    opts: *child_opts,
                                });
                            }
                            Err(err) => {
                                self.pop_frame();
                                self.pending_res = Some(Err(err));
                            }
                        }
                    }
                }
                EncodeFrame::Instance {
                    entries,
                    idx,
                    cur_key,
                    cur_is_flat,
                    child_opts,
                    out,
                } => {
                    if *idx >= entries.len() {
                        let obj = JsonNode::Object(std::mem::take(out));
                        self.pop_frame();
                        self.pending_res = Some(Ok(obj));
                    } else {
                        let i = *idx;
                        *idx += 1;
                        *cur_key = std::mem::take(&mut entries[i].0);
                        *cur_is_flat = entries[i].2;
                        self.pending_task = Some(EncodeTask {
                            r_val: entries[i].1,
                            opts: *child_opts,
                        });
                    }
                }
                EncodeFrame::AfterToJsonHook | EncodeFrame::FormatHookException(_) => {
                    unreachable!()
                }
            }
        }
    }
}

// ============================================================================
// Top-Level DriverState Enum & `baml_rt_driver_resume`
// ============================================================================

/// The resumable operation a [`DriverState`] runs.
enum DriverKind {
    Eq(EqDriver),
    Format(FormatOpDriver),
    MapOp(MapOpDriver),
    Compare(CompareDriver),
    HashStructural(HashStructuralDriver),
    JsonDecode(JsonDecodeDriver),
    JsonEncode(JsonEncodeDriver),
}

type DriverStepFn =
    fn(&mut DriverKind, &mut OSWorker, &RootPool, Option<Value>) -> DriverStep<Value>;

/// A suspended resumable operation and the function that advances it.
///
/// Selecting `step_fn` where the operation starts rather than matching every
/// variant inside `baml_rt_driver_resume` lets `wasm-ld --gc-sections` drop
/// every unused driver from statically linked binaries.
struct DriverState {
    kind: DriverKind,
    step_fn: DriverStepFn,
}

macro_rules! driver_kind {
    ($ctor:ident, $step:ident, $variant:ident, $ty:ty, |$d:ident, $w:ident, $pool:ident, $ret:ident| $body:expr) => {
        fn $step(
            kind: &mut DriverKind,
            $w: &mut OSWorker,
            $pool: &RootPool,
            $ret: Option<Value>,
        ) -> DriverStep<Value> {
            let DriverKind::$variant($d) = kind else {
                unreachable!("driver step function does not match its kind")
            };
            $body
        }

        impl DriverState {
            #[inline]
            fn $ctor(d: $ty) -> Self {
                DriverState {
                    kind: DriverKind::$variant(d),
                    step_fn: $step,
                }
            }
        }
    };
}

driver_kind!(
    eq,
    step_eq,
    Eq,
    EqDriver,
    |d, w, pool, hook_ret| match d.step(w, pool, hook_ret) {
        DriverStep::Done(eq) => DriverStep::Done(Value::boolean(eq)),
        DriverStep::Call(c) => DriverStep::Call(c),
    }
);
driver_kind!(
    format,
    step_format,
    Format,
    FormatOpDriver,
    |d, w, pool, hook_ret| d.step(w, pool, hook_ret)
);
driver_kind!(
    map_op,
    step_map_op,
    MapOp,
    MapOpDriver,
    |d, w, pool, hook_ret| d.step(w, pool, hook_ret)
);
driver_kind!(
    compare,
    step_compare,
    Compare,
    CompareDriver,
    |d, w, pool, hook_ret| d.step(w, pool, hook_ret)
);
driver_kind!(
    hash_structural,
    step_hash_structural,
    HashStructural,
    HashStructuralDriver,
    |d, w, pool, hook_ret| d.step(w, pool, hook_ret)
);
driver_kind!(
    json_decode,
    step_json_decode,
    JsonDecode,
    JsonDecodeDriver,
    |d, w, pool, hook_ret| d.step(w, pool, hook_ret)
);
driver_kind!(
    json_encode,
    step_json_encode,
    JsonEncode,
    JsonEncodeDriver,
    |d, w, pool, hook_ret| d.step(w, pool, hook_ret)
);

impl DriverState {
    #[inline]
    fn handles_exception(&self) -> bool {
        matches!(
            self.kind,
            DriverKind::JsonDecode(_)
                | DriverKind::JsonEncode(_)
                | DriverKind::MapOp(MapOpDriver {
                    phase: MapOpPhase::FormatMissingKey(_),
                    ..
                })
        )
    }

    #[inline]
    fn step(
        &mut self,
        w: &mut OSWorker,
        pool: &RootPool,
        hook_ret: Option<Value>,
    ) -> DriverStep<Value> {
        (self.step_fn)(&mut self.kind, w, pool, hook_ret)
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
                call.type_arg_count,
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
    state_hdr: u64,
    state_pay: u64,
    roots_hdr: u64,
    roots_pay: u64,
    ret_hdr: u64,
    ret_pay: u64,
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
                call.type_arg_count,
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
    lhs_hdr: u64,
    lhs_pay: u64,
    rhs_hdr: u64,
    rhs_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let lhs = value_from_parts(lhs_hdr, lhs_pay);
    let rhs = value_from_parts(rhs_hdr, rhs_pay);
    let mark = w.root_mark();
    let r_l = w.push_root(lhs);
    let r_r = w.push_root(rhs);
    if let Ok(eq) = unsafe { value_eq_fast(w, lhs, rhs) } {
        w.pop_roots_to(mark);
        return step.write_done(Value::boolean(eq));
    }
    let lhs = w.get_root(r_l);
    let rhs = w.get_root(r_r);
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
            && let Some(eq_fn) = lookup_class_hook(w, unsafe { ca.as_ref() }, HookKind::Eq)
        {
            return step.write_tail_call(eq_fn.cast::<c_void>(), [lhs, rhs], 2, Value::NULL, 0);
        }
    }
    start_with_2_roots(
        w,
        lhs,
        rhs,
        |rl, rr| DriverState::eq(EqDriver::new(rl, rr)),
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_to_string_start(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    if let Ok(s) = unsafe { format_value_fast(w, val, false) } {
        w.pop_roots_to(mark);
        return step.write_done(w.alloc_string_val(&s));
    }
    let val = w.get_root(r_val);
    w.pop_roots_to(mark);
    // Single-step tail call when top-level `val` has `$hook.to_string`!
    if let Some(cls_ref) = unsafe { instance_class_ref(val) }
        && let Some(to_str_fn) = lookup_class_hook(w, cls_ref, HookKind::ToString)
    {
        return step.write_tail_call(
            to_str_fn.cast::<c_void>(),
            [val, Value::NULL],
            1,
            Value::NULL,
            0,
        );
    }
    start_with_1_root(
        w,
        val,
        |r_v| {
            DriverState::format(FormatOpDriver {
                sub: Some(FormatDriver::new(r_v, false)),
                mode: FormatOpDriverMode::ReturnString,
            })
        },
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_to_string_default_start(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    if let Ok(s) = unsafe { format_value_fast(w, val, true) } {
        w.pop_roots_to(mark);
        return step.write_done(w.alloc_string_val(&s));
    }
    let val = w.get_root(r_val);
    w.pop_roots_to(mark);
    start_with_1_root(
        w,
        val,
        |r_v| {
            DriverState::format(FormatOpDriver {
                sub: Some(FormatDriver::new(r_v, true)),
                mode: FormatOpDriverMode::ReturnString,
            })
        },
        step,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_error_context_to_string_start(
    worker: *mut OSWorker,
    hdr: u64,
    pay: u64,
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
    for (i, &(r_err, r_trace)) in links.iter().rev().enumerate() {
        if i > 0 {
            text.push_str(CHAIN_SEP);
        }
        let trace_str = unsafe { format_stack_trace_value(w.get_root(r_trace)) };
        let _ = write!(text, "{trace_str}");
        let err_val = w.get_root(r_err);
        let err_str = unsafe { format_error_value_structural(w, err_val) };
        let _ = write!(text, "\n{err_str}");
    }
    w.pop_roots_to(mark);
    let res = w.alloc_string_val(text.trim_end());
    step.write_done(res)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_join_start(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    sep_hdr: u64,
    sep_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let arr = value_from_parts(arr_hdr, arr_pay);
    let sep = value_from_parts(sep_hdr, sep_pay);
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_sep = w.push_root(sep);
    if let Ok(res) = unsafe { array_join_fast(w, arr, sep) } {
        w.pop_roots_to(mark);
        return step.write_done(res);
    }
    let arr = w.get_root(r_arr);
    let sep_str = unsafe { read_str(w.get_root(r_sep)).unwrap_or("") }.to_string();
    w.pop_roots_to(mark);
    start_with_1_root(
        w,
        arr,
        |r_arr| {
            DriverState::format(FormatOpDriver {
                sub: None,
                mode: FormatOpDriverMode::ArrayJoin {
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

fn baml_log_level_enabled(level: u8) -> bool {
    #[cfg(not(target_family = "wasm"))]
    let max_level: i8 = match std::env::var("BAML_LOG") {
        Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "off" => -1,
            "error" => 0,
            "warn" => 1,
            "info" | "" => 2,
            "debug" => 3,
            "trace" => 4,
            _ => 2,
        },
        Err(_) => 2,
    };
    #[cfg(target_family = "wasm")]
    let max_level: i8 = 2;
    i8::try_from(level).unwrap_or(2) <= max_level
}

fn write_baml_log_line(level: u8, message: &str) {
    let prefix = match level {
        0 => "[ERROR] ",
        1 => "[WARN] ",
        2 => "[INFO] ",
        3 => "[DEBUG] ",
        _ => "[INFO] ",
    };
    #[cfg(not(target_family = "wasm"))]
    let stream = if std::env::var_os("BAML_LOG_STREAM").is_some_and(|v| v == "stdout") {
        crate::output::OutputStream::Stdout
    } else {
        crate::output::OutputStream::Stderr
    };
    #[cfg(target_family = "wasm")]
    let stream = crate::output::OutputStream::Stderr;

    let mut line = Vec::with_capacity(prefix.len() + message.len());
    line.extend_from_slice(prefix.as_bytes());
    line.extend_from_slice(message.as_bytes());
    crate::output::write_line(stream, &line);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_log_emit_start(
    worker: *mut OSWorker,
    argv_ptr: *const Value,
    argc: usize,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let args = if argc == 0 || argv_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(argv_ptr, argc) }
    };
    // Signature of `log._emit`:
    //   (level: int, data: unknown, event_name: string?,
    //    file: string, line: int, column: int, function_name: string, package_name: string)
    let level: u8 = args
        .first()
        .and_then(|v| v.as_int())
        .and_then(|n| u8::try_from(n).ok())
        .unwrap_or(2);
    if !baml_log_level_enabled(level) {
        return step.write_done(Value::NULL);
    }
    let val = args.get(1).copied().unwrap_or(Value::NULL);
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    if let Ok(s) = unsafe { format_value_fast(w, val, false) } {
        w.pop_roots_to(mark);
        w.in_native(|| {
            write_baml_log_line(level, &s);
        });
        return step.write_done(Value::NULL);
    }
    let val = w.get_root(r_val);
    w.pop_roots_to(mark);
    start_with_1_root(
        w,
        val,
        |r_v| {
            DriverState::format(FormatOpDriver {
                sub: Some(FormatDriver::new(r_v, false)),
                mode: FormatOpDriverMode::Eprintln { level },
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
    let driver = DriverState::map_op(MapOpDriver {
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
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let map = value_from_parts(map_hdr, map_pay);
    let key = value_from_parts(key_hdr, key_pay);
    let mark = w.root_mark();
    let r_m = w.push_root(map);
    let r_k = w.push_root(key);
    if let Ok(found) = unsafe { map_has_fast(w, map, key) } {
        w.pop_roots_to(mark);
        return step.write_done(Value::boolean(found));
    }
    let map = w.get_root(r_m);
    let key = w.get_root(r_k);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::Has, map, key, Value::NULL, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_or_null_start(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let map = value_from_parts(map_hdr, map_pay);
    let key = value_from_parts(key_hdr, key_pay);
    let mark = w.root_mark();
    let r_m = w.push_root(map);
    let r_k = w.push_root(key);
    if let Ok(val) = unsafe { map_get_or_null_fast(w, map, key) } {
        w.pop_roots_to(mark);
        return step.write_done(val);
    }
    let map = w.get_root(r_m);
    let key = w.get_root(r_k);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::GetOrNull, map, key, Value::NULL, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_start(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let map = value_from_parts(map_hdr, map_pay);
    let key = value_from_parts(key_hdr, key_pay);
    let mark = w.root_mark();
    let r_m = w.push_root(map);
    let r_k = w.push_root(key);
    if let Ok(val) = unsafe { map_get_fast(w, map, key) } {
        w.pop_roots_to(mark);
        return step.write_done(val);
    }
    let map = w.get_root(r_m);
    let key = w.get_root(r_k);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::Get, map, key, Value::NULL, step)
}

/// Single-lookup `Map.set` returning the previous value (or `NULL` if absent) (`NB-34`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_set_start(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    val_hdr: u64,
    val_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let map = value_from_parts(map_hdr, map_pay);
    let key = value_from_parts(key_hdr, key_pay);
    let val = value_from_parts(val_hdr, val_pay);
    let mark = w.root_mark();
    let r_m = w.push_root(map);
    let r_k = w.push_root(key);
    let r_v = w.push_root(val);
    if let Ok(prev) = unsafe { map_set_fast(w, map, key, val) } {
        w.pop_roots_to(mark);
        return step.write_done(prev);
    }
    let map = w.get_root(r_m);
    let key = w.get_root(r_k);
    let val = w.get_root(r_v);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::SetReturningPrev, map, key, val, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_remove_start(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let map = value_from_parts(map_hdr, map_pay);
    let key = value_from_parts(key_hdr, key_pay);
    let mark = w.root_mark();
    let r_m = w.push_root(map);
    let r_k = w.push_root(key);
    if let Ok(removed) = unsafe { map_remove_fast(w, map, key) } {
        w.pop_roots_to(mark);
        return step.write_done(removed);
    }
    let map = w.get_root(r_m);
    let key = w.get_root(r_k);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::Remove, map, key, Value::NULL, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_or_insert_start(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    def_hdr: u64,
    def_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let map = value_from_parts(map_hdr, map_pay);
    let key = value_from_parts(key_hdr, key_pay);
    let def = value_from_parts(def_hdr, def_pay);
    let mark = w.root_mark();
    let r_m = w.push_root(map);
    let r_k = w.push_root(key);
    let r_d = w.push_root(def);
    if let Ok(val) = unsafe { map_get_or_insert_fast(w, map, key, def) } {
        w.pop_roots_to(mark);
        return step.write_done(val);
    }
    let map = w.get_root(r_m);
    let key = w.get_root(r_k);
    let def = w.get_root(r_d);
    w.pop_roots_to(mark);
    start_map_op_driver(w, MapOpKind::GetOrInsert, map, key, def, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_compare_structural_default_start(
    worker: *mut OSWorker,
    ordering_enum: *const u8,
    compare_iface: *const u8,
    lhs_hdr: u64,
    lhs_pay: u64,
    rhs_hdr: u64,
    rhs_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let ordering_enum = unsafe { ThinPtr::<EnumObject>::from_raw_addr(ordering_enum) };
    let compare_iface = unsafe { ThinPtr::<InterfaceObject>::from_raw_addr(compare_iface) };
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let lhs = value_from_parts(lhs_hdr, lhs_pay);
    let rhs = value_from_parts(rhs_hdr, rhs_pay);
    let mark = w.root_mark();
    let r_l = w.push_root(lhs);
    let r_r = w.push_root(rhs);
    if let Ok(ord) = unsafe { compare_structural_fast(w, compare_iface, lhs, rhs) } {
        w.pop_roots_to(mark);
        return step.write_done(ordering_to_baml_value(w, ordering_enum, ord));
    }
    let lhs = w.get_root(r_l);
    let rhs = w.get_root(r_r);
    w.pop_roots_to(mark);
    start_with_2_roots(
        w,
        lhs,
        rhs,
        |r_l, r_r| {
            DriverState::compare(CompareDriver {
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
    hasher_iface: *const u8,
    equals_iface: *const u8,
    val_hdr: u64,
    val_pay: u64,
    state_hdr: u64,
    state_pay: u64,
    step: *mut HookStepOut,
) -> u8 {
    let hasher_iface = unsafe { ThinPtr::<InterfaceObject>::from_raw_addr(hasher_iface) };
    let equals_iface = unsafe { ThinPtr::<InterfaceObject>::from_raw_addr(equals_iface) };
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    let state = value_from_parts(state_hdr, state_pay);
    // Root `val` and `state` across `hash_structural_fast`: hashing a `Map`
    // entry allocates a temporary `DefaultHasher` before potentially hitting a
    // nested custom `Equals.hash` override and returning `Err(NeedsResumable)`.
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    let r_state = w.push_root(state);
    if unsafe { hash_structural_fast(w, equals_iface, val, state) }.is_ok() {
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
            DriverState::hash_structural(HashStructuralDriver {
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
    lhs_hdr: u64,
    lhs_pay: u64,
    rhs_hdr: u64,
    rhs_pay: u64,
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

fn start_json_parse_from_node_owned(
    w: &mut OSWorker,
    node: JsonNode,
    owned_ty: OwnedJsonTy,
    opts: JsonReadOpts,
    step: &mut HookStepOut,
) -> u8 {
    match unsafe { parse_json_node_fast(w, &node, owned_ty.as_borrowed(), opts) } {
        Ok(val) => step.write_done(val),
        Err(FastDecodeErr::Decode(err)) => {
            throw_json_decode_error(w, &err);
            step.write_done(Value::NULL)
        }
        Err(FastDecodeErr::NeedsResumable) => {
            let mark = w.root_mark();
            let pool = RootPool::new(w);
            let driver = DriverState::json_decode(JsonDecodeDriver::new(node, owned_ty, opts));
            start_driver(w, &pool, mark, driver, step)
        }
    }
}

/// Starts a resumable JSON decode from an already-parsed [`serde_json::Value`] (used by `cli_entry`).
pub(crate) unsafe fn start_json_parse_from_node(
    w: &mut OSWorker,
    node: serde_json::Value,
    ty: *const TypeObject,
    opts: JsonReadOpts,
    step: &mut HookStepOut,
) -> u8 {
    let owned_ty = OwnedJsonTy::from_ptr(ty);
    let json_node = match JsonNode::from_serde(node) {
        Ok(n) => n,
        Err(msg) => {
            throw_json_parse_error(w, &msg);
            return step.write_done(Value::NULL);
        }
    };
    start_json_parse_from_node_owned(w, json_node, owned_ty, opts, step)
}

/// Starts a resumable JSON decode from a raw UTF-8 JSON string (used by `cli_entry`).
#[cfg(not(stackless))]
pub(crate) unsafe fn start_json_parse_from_str(
    w: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
    opts: JsonReadOpts,
    step: &mut HookStepOut,
) -> u8 {
    let owned_ty = OwnedJsonTy::from_ptr(ty);
    match unsafe { crate::json_stream::parse_json_str_direct(w, raw, owned_ty.as_borrowed(), opts) }
    {
        Ok(val) => return step.write_done(val),
        Err(crate::json_stream::DirectParseErr::Parse(msg)) => {
            throw_json_parse_error(w, &msg);
            return step.write_done(Value::NULL);
        }
        Err(crate::json_stream::DirectParseErr::Fallback) => {}
    }
    let json_node = match crate::json_stream::parse_json_str_to_node(w, raw) {
        Ok(n) => n,
        Err(msg) => {
            throw_json_parse_error(w, &msg);
            return step.write_done(Value::NULL);
        }
    };
    start_json_parse_from_node_owned(w, json_node, owned_ty, opts, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse_start(
    worker: *mut OSWorker,
    json_hdr: u64,
    json_pay: u64,
    aliased: i64,
    ty: *const TypeObject,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let json_str = value_from_parts(json_hdr, json_pay);
    let owned_ty = OwnedJsonTy::from_ptr(ty);
    // Copy out of the GC heap before streaming allocations can trigger a moving GC.
    let Some(raw) = (unsafe { read_str(json_str) }).map(str::to_owned) else {
        throw_json_parse_error(w, "expected string input");
        return step.write_done(Value::NULL);
    };
    let opts = JsonReadOpts {
        aliased: aliased != 0,
        skip_top_custom_hook: false,
        structural_only: false,
    };
    match unsafe {
        crate::json_stream::parse_json_str_direct(w, &raw, owned_ty.as_borrowed(), opts)
    } {
        Ok(val) => return step.write_done(val),
        Err(crate::json_stream::DirectParseErr::Parse(msg)) => {
            throw_json_parse_error(w, &msg);
            return step.write_done(Value::NULL);
        }
        Err(crate::json_stream::DirectParseErr::Fallback) => {}
    }
    let json_node = match crate::json_stream::parse_json_str_to_node(w, &raw) {
        Ok(n) => n,
        Err(msg) => {
            throw_json_parse_error(w, &msg);
            return step.write_done(Value::NULL);
        }
    };
    start_json_parse_from_node_owned(w, json_node, owned_ty, opts, step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_to_start(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    aliased: i64,
    ty: *const TypeObject,
    skip_top_custom_hook: i64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    let owned_ty = OwnedJsonTy::from_ptr(ty);
    let opts = JsonReadOpts {
        aliased: aliased != 0,
        skip_top_custom_hook: skip_top_custom_hook != 0,
        structural_only: false,
    };
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    match unsafe {
        crate::json_stream::decode_baml_val_direct(
            w,
            w.get_root(r_val),
            owned_ty.as_borrowed(),
            opts,
        )
    } {
        crate::json_stream::DirectToOutcome::Ok(decoded) => {
            w.pop_roots_to(mark);
            return step.write_done(decoded);
        }
        crate::json_stream::DirectToOutcome::Fatal(err) => {
            w.pop_roots_to(mark);
            throw_json_decode_error(w, &err);
            return step.write_done(Value::NULL);
        }
        crate::json_stream::DirectToOutcome::Fallback => {}
    }
    let node_res = unsafe { JsonNode::from_baml_json(w, w.get_root(r_val)) };
    w.pop_roots_to(mark);
    let node = match node_res {
        Ok(n) => n,
        Err(err) => {
            throw_json_decode_error(w, &err);
            return step.write_done(Value::NULL);
        }
    };
    start_json_parse_from_node_owned(w, node, owned_ty, opts, step)
}

fn start_json_encode(
    w: &mut OSWorker,
    val: Value,
    opts: JsonWriteOpts,
    output: EncodeOutput,
    step: &mut HookStepOut,
) -> u8 {
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    match unsafe { value_to_json_node_fast(w, val, opts) } {
        Ok(node) => {
            w.pop_roots_to(mark);
            match output {
                EncodeOutput::Text(indent) => match node.write_json_text(&indent) {
                    Ok(s) => step.write_done(w.alloc_string_val(&s)),
                    Err(err) => {
                        throw_json_serialization_error(w, &err);
                        step.write_done(Value::NULL)
                    }
                },
                EncodeOutput::JsonValue(to_value) => step.write_done(to_value(&node, w)),
            }
        }
        Err(FastSerializeErr::Serialize(err)) => {
            w.pop_roots_to(mark);
            throw_json_serialization_error(w, &err);
            step.write_done(Value::NULL)
        }
        Err(FastSerializeErr::NeedsResumable) => {
            let live_val = w.get_root(r_val);
            w.pop_roots_to(mark);
            start_with_1_root(
                w,
                live_val,
                |r_v| DriverState::json_encode(JsonEncodeDriver::new(r_v, opts, output)),
                step,
            )
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_stringify_start(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    aliased: i64,
    indent_hdr: u64,
    indent_pay: u64,
    omit_nulls: i64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    let indent_val = value_from_parts(indent_hdr, indent_pay);
    let indent_str = match unsafe { validate_indent(indent_val) } {
        Ok(s) => s,
        Err(err) => {
            throw_json_serialization_error(w, &err);
            return step.write_done(Value::NULL);
        }
    };
    let opts = JsonWriteOpts {
        aliased: aliased != 0,
        omit_nulls: omit_nulls != 0,
        skip_top_custom_hook: false,
        reject_non_finite: true,
    };
    start_json_encode(w, val, opts, EncodeOutput::Text(indent_str), step)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_from_start(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    aliased: i64,
    omit_nulls: i64,
    skip_top_custom_hook: i64,
    step: *mut HookStepOut,
) -> u8 {
    let w = unsafe { &mut *worker };
    let step = unsafe { init_step_out(step) };
    let val = value_from_parts(val_hdr, val_pay);
    let opts = JsonWriteOpts {
        aliased: aliased != 0,
        omit_nulls: omit_nulls != 0,
        skip_top_custom_hook: skip_top_custom_hook != 0,
        reject_non_finite: false,
    };
    start_json_encode(
        w,
        val,
        opts,
        EncodeOutput::JsonValue(JsonNode::to_baml_json),
        step,
    )
}
