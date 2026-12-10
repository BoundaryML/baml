//! BEP-092 C-ABI runtime hooks exported by `bex2_runtime` and imported by `baml_native_rt`,
//! plus startup static metadata materialization (`baml_rt_init_static_metadata`).

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex,
        atomic::{AtomicPtr, Ordering},
    },
};

use baml_type::RealizedTy;
use bex2_abi::{
    OSWorker, OSWorkerHeader, RtPanic, StaticRuntimeTables, TAG_OBJ_TYPE, WellKnownClass,
    array_storage_data_ptr, instance_slots_ptr, register_async_op_root_visitor,
    rust_instance_to_value, value_as_raw_ptr,
};
use bex2_heap::RootVisitor;
use bex2_heap_types::{
    ArrayObject, ClassObject, EnumObject, Object, RustInstanceData, RustPayloadVTable, ThinPtr,
    TypeHead, TypeObject, Value,
};
use bex2_scheduler::{
    BexTask, IoPollerOps, NativeAsyncOps, NetWaitOps, Scheduler, SchedulerWakeGate,
    get_or_init_io_poller, io_poller_state, register_io_poller_raw, register_native_async_ops,
    register_net_wait_ops,
};

use crate::static_materialize::{
    MaterializedProgram, MaterializedWellKnown, materialize_static_metadata,
};

/// Link-time BEP-092 C-ABI fingerprint symbol (`NB-76`).
///
/// Generated `glue.rs` crates reference this symbol via `baml_native_rt::__glue::verify_abi_link()`
/// so linking an ABI-mismatched native crate against `bex2_runtime` fails at link time.
/// SYNC: must match `baml_native_rt` (verified in `bex2_runtime/tests/runtime_tests.rs`).
#[unsafe(no_mangle)]
pub static baml_abi_v6_4a2e8c1b: u8 = 0;

// ============================================================================
// Static Metadata Materialization
// ============================================================================

type StaticMetaInitKey = (usize, usize, usize, usize);

#[expect(
    dead_code,
    reason = "keeps the materialized Box<MaterializedProgram> alive for the process"
)]
struct AnchoredProgram(Box<MaterializedProgram>);

static MATERIALIZED_PROGRAMS: Mutex<Vec<AnchoredProgram>> = Mutex::new(Vec::new());
static INITIALIZED_STATIC_META: Mutex<Vec<(StaticMetaInitKey, MaterializedWellKnown, usize)>> =
    Mutex::new(Vec::new());

fn install_well_known(worker: *mut OSWorker, wk: MaterializedWellKnown, program_addr: usize) {
    if worker.is_null() {
        return;
    }
    let w = unsafe { &mut *worker };
    {
        let rt = w.runtime();
        if program_addr != 0 {
            // SAFETY: `program_addr` points to an anchored `'static` `MaterializedProgram`.
            unsafe { rt.set_static_program(program_addr as *mut c_void) };
        }
        for kind in WellKnownClass::ALL {
            if let Some(cls) = wk.classes[kind.index()] {
                rt.set_well_known_class(kind, Some(cls));
            }
        }
        if wk.ordering_enum.is_some() {
            rt.set_ordering_enum(wk.ordering_enum);
        }
    }
    if !w.runtime().has_stack_overflow_pair() {
        let (so_exc, so_ctx) =
            w.build_panic_with_cause(RtPanic::StackOverflow("stack overflow"), Value::NULL);
        w.runtime().install_stack_overflow_pair(so_exc, so_ctx);
    }
}

/// Decodes Borsh-encoded static program metadata, materializes its `'static`
/// [`bex2_heap_types::PackageArena`], populates `tables`, and caches well-known
/// builtin class/enum pointers on `worker.runtime().well_known`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_init_static_metadata(
    worker: *mut OSWorker,
    meta_ptr: *const u8,
    meta_len: usize,
    fn_ptrs: *const *const u8,
    fn_ptr_count: usize,
    tables: *const StaticRuntimeTables,
) {
    if meta_ptr.is_null() || meta_len == 0 || tables.is_null() {
        return;
    }
    let init_key = (
        meta_ptr as usize,
        meta_len,
        fn_ptrs as usize,
        tables as usize,
    );
    if let Ok(inited) = INITIALIZED_STATIC_META.lock()
        && let Some(&(_, wk, prog_addr)) = inited.iter().find(|(k, _, _)| *k == init_key)
    {
        install_well_known(worker, wk, prog_addr);
        return;
    }
    let meta_slice = unsafe { std::slice::from_raw_parts(meta_ptr, meta_len) };
    let fn_slice = if fn_ptrs.is_null() || fn_ptr_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(fn_ptrs, fn_ptr_count) }
    };
    let program = Box::new(unsafe { materialize_static_metadata(meta_slice, fn_slice, &*tables) });
    let wk = program.well_known();
    let prog_addr = std::ptr::from_ref::<MaterializedProgram>(&*program) as usize;
    install_well_known(worker, wk, prog_addr);

    if let Ok(mut inited) = INITIALIZED_STATIC_META.lock() {
        inited.push((init_key, wk, prog_addr));
    }
    if let Ok(mut programs) = MATERIALIZED_PROGRAMS.lock() {
        programs.push(AnchoredProgram(program));
    }
}

// ============================================================================
// Strings & Bytes
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_string(
    worker: *mut OSWorker,
    ptr: *const u8,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let bytes = if ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    let s = std::str::from_utf8(bytes).unwrap_or("");
    let val = w.alloc_string_val(s);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_bytes(
    worker: *mut OSWorker,
    ptr: *const u8,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let bytes = if ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    let val = w.alloc_bytes_val(bytes);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_bigint(
    worker: *mut OSWorker,
    le_bytes_ptr: *const u8,
    le_bytes_len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = if le_bytes_ptr.is_null() || le_bytes_len == 0 {
        w.alloc_bigint_val(&[0])
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(le_bytes_ptr, le_bytes_len) };
        let bi = num_bigint::BigInt::from_signed_bytes_le(bytes);
        crate::ops::alloc_num_bigint(w, &bi)
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_argv_visit(
    worker: *mut OSWorker,
    user_data: *mut c_void,
    push_fn: unsafe extern "C" fn(*mut c_void, *const u8, usize),
) {
    let args = if worker.is_null() {
        std::env::args().collect()
    } else {
        unsafe { &*worker }.runtime().argv()
    };
    for arg in &args {
        unsafe { push_fn(user_data, arg.as_ptr(), arg.len()) };
    }
}

// ============================================================================
// Runtime TypeObject Constructors (BEP-092 container element/key/value types)
// ============================================================================

#[inline]
unsafe fn read_type_ptr_or_unknown(w: &OSWorker, ty_ptr: *const Value) -> ThinPtr<TypeObject> {
    if ty_ptr.is_null() {
        return w.sentinels().unknown_type;
    }
    crate::reflect::type_val_to_ptr(unsafe { *ty_ptr })
        .unwrap_or_else(|| w.sentinels().unknown_type)
}

#[inline]
unsafe fn read_realized_or_unknown(ty_ptr: *const Value) -> RealizedTy<TypeHead> {
    if ty_ptr.is_null() {
        return RealizedTy::Unknown;
    }
    crate::reflect::read_type_ty(unsafe { *ty_ptr }).unwrap_or(RealizedTy::Unknown)
}

/// Returns a [`TypeObject`] `Value` for a primitive type tag:
/// `0 = unknown`, `1 = null`, `2 = bool`, `3 = int`, `4 = float`,
/// `5 = string`, `6 = uint8array`, `7 = bigint`, `8 = type`, `9 = never`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_prim(
    worker: *mut OSWorker,
    kind: u8,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = if kind == 9 {
        crate::reflect::alloc_type_val(w, RealizedTy::Never)
    } else {
        let s = w.sentinels();
        let ptr = match kind {
            1 => s.null_type,
            2 => s.bool_type,
            3 => s.int_type,
            4 => s.float_type,
            5 => s.string_type,
            6 => s.uint8array_type,
            7 => s.bigint_type,
            8 => s.type_type,
            _ => s.unknown_type,
        };
        unsafe { Value::object(TAG_OBJ_TYPE, ptr.cast::<Object>()) }
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns a [`TypeObject`] `Value` for a non-generic class descriptor pointer (`__baml_class_*`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_class(
    worker: *mut OSWorker,
    class_ptr: *const u8,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = if let Some(nn) = NonNull::new(class_ptr.cast_mut().cast::<()>()) {
        let cls = unsafe { ThinPtr::<ClassObject>::from_addr(nn) };
        let cls_ref = unsafe { cls.as_ref() };
        let head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls.cast::<Object>()) };
        crate::reflect::alloc_type_val(w, RealizedTy::Class(head, Box::new([])))
    } else {
        unsafe { Value::object(TAG_OBJ_TYPE, w.sentinels().unknown_type.cast::<Object>()) }
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns a [`TypeObject`] `Value` for an enum descriptor pointer (`__baml_enum_*`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_enum(
    worker: *mut OSWorker,
    enum_ptr: *const u8,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = if let Some(nn) = NonNull::new(enum_ptr.cast_mut().cast::<()>()) {
        let en = unsafe { ThinPtr::<EnumObject>::from_addr(nn) };
        let en_ref = unsafe { en.as_ref() };
        let head = unsafe { TypeHead::new(*en_ref.type_tag(), en.cast::<Object>()) };
        crate::reflect::alloc_type_val(w, RealizedTy::Enum(head))
    } else {
        unsafe { Value::object(TAG_OBJ_TYPE, w.sentinels().unknown_type.cast::<Object>()) }
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns a [`TypeObject`] `Value` for `elem_ty[]`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_list(
    worker: *mut OSWorker,
    elem_ty: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let inner = unsafe { read_realized_or_unknown(elem_ty) };
    let val = crate::reflect::alloc_type_val(w, RealizedTy::List(Box::new(inner)));
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns a [`TypeObject`] `Value` for `map<key_ty, val_ty>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_map(
    worker: *mut OSWorker,
    key_ty: *const Value,
    val_ty: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let key = unsafe { read_realized_or_unknown(key_ty) };
    let value = unsafe { read_realized_or_unknown(val_ty) };
    let val = crate::reflect::alloc_type_val(
        w,
        RealizedTy::Map {
            key: Box::new(key),
            value: Box::new(value),
        },
    );
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns a [`TypeObject`] `Value` for `inner_ty?` (`inner_ty | null`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_optional(
    worker: *mut OSWorker,
    inner_ty: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let inner = unsafe { read_realized_or_unknown(inner_ty) };
    let val = crate::reflect::alloc_type_val(w, RealizedTy::optional(inner));
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns a [`TypeObject`] `Value` for `(elem_tys[0], ..., elem_tys[len-1])`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_tuple(
    worker: *mut OSWorker,
    elem_tys: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let elems: Box<[RealizedTy<TypeHead>]> = if elem_tys.is_null() || len == 0 {
        Box::new([])
    } else {
        let slice = unsafe { std::slice::from_raw_parts(elem_tys, len) };
        slice
            .iter()
            .map(|tv| crate::reflect::read_type_ty(*tv).unwrap_or(RealizedTy::Unknown))
            .collect()
    };
    let val = crate::reflect::alloc_type_val(w, RealizedTy::Tuple(elems));
    if !out.is_null() {
        unsafe { *out = val };
    }
}

// ============================================================================
// Arrays, Maps, Tuples
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_typed_array(
    worker: *mut OSWorker,
    elem_ty: *const Value,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let r_ty = (!elem_ty.is_null()).then(|| w.push_root(unsafe { *elem_ty }));
    let mut roots = Vec::with_capacity(len);
    if !elems.is_null() && len > 0 {
        let slice = unsafe { std::slice::from_raw_parts(elems, len) };
        for &v in slice {
            roots.push(w.push_root(v));
        }
    }
    let elem_ty_ptr = r_ty
        .and_then(|r| crate::reflect::type_val_to_ptr(w.get_root(r)))
        .unwrap_or_else(|| w.sentinels().unknown_type);
    let arr_val = w.alloc_array_val(len, elem_ty_ptr);
    let arr_obj = value_as_raw_ptr(arr_val).cast::<ArrayObject>();
    if len > 0 {
        let st_ptr = unsafe { (*arr_obj).ptr };
        let dst = unsafe { array_storage_data_ptr(st_ptr.addr().as_ptr().cast::<u8>()) };
        let no_gc = w.no_gc();
        for (i, &r_idx) in roots.iter().enumerate() {
            let v = w.get_root(r_idx);
            w.heap().store_slot(no_gc, unsafe { &*dst.add(i) }, v);
        }
        unsafe {
            w.heap()
                .publish_array_len_and_storage(no_gc, arr_obj, len, st_ptr);
        }
    }
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = arr_val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_array(
    worker: *mut OSWorker,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    unsafe { baml_native_rt_alloc_typed_array(worker, ptr::null(), elems, len, out) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_typed_map(
    worker: *mut OSWorker,
    key_ty: *const Value,
    val_ty: *const Value,
    keys: *const Value,
    vals: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let r_kty = (!key_ty.is_null()).then(|| w.push_root(unsafe { *key_ty }));
    let r_vty = (!val_ty.is_null()).then(|| w.push_root(unsafe { *val_ty }));
    let mut k_roots = Vec::with_capacity(len);
    let mut v_roots = Vec::with_capacity(len);
    if !keys.is_null() && !vals.is_null() && len > 0 {
        let ks = unsafe { std::slice::from_raw_parts(keys, len) };
        let vs = unsafe { std::slice::from_raw_parts(vals, len) };
        for i in 0..len {
            k_roots.push(w.push_root(ks[i]));
            v_roots.push(w.push_root(vs[i]));
        }
    }
    let unknown_ty = w.sentinels().unknown_type;
    let k_ty_ptr = r_kty
        .and_then(|r| crate::reflect::type_val_to_ptr(w.get_root(r)))
        .unwrap_or(unknown_ty);
    let v_ty_ptr = r_vty
        .and_then(|r| crate::reflect::type_val_to_ptr(w.get_root(r)))
        .unwrap_or(unknown_ty);
    let map_val = w.alloc_map_val(len, k_ty_ptr, v_ty_ptr);
    let r_map = w.push_root(map_val);
    for i in 0..len {
        let cur_map = w.get_root(r_map);
        let k = w.get_root(k_roots[i]);
        let v = w.get_root(v_roots[i]);
        unsafe { crate::ops::map_set(w, cur_map, k, v) };
        if w.has_exception() {
            break;
        }
    }
    let final_map = w.get_root(r_map);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = final_map };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_map(
    worker: *mut OSWorker,
    keys: *const Value,
    vals: *const Value,
    len: usize,
    out: *mut Value,
) {
    unsafe {
        baml_native_rt_alloc_typed_map(worker, ptr::null(), ptr::null(), keys, vals, len, out);
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_new_typed(
    worker: *mut OSWorker,
    elem_ty: *const Value,
    cap: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let ty_ptr = unsafe { read_type_ptr_or_unknown(w, elem_ty) };
    let arr_val = w.alloc_array_val(cap, ty_ptr);
    if !out.is_null() {
        unsafe { *out = arr_val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_new(
    worker: *mut OSWorker,
    cap: usize,
    out: *mut Value,
) {
    unsafe { baml_native_rt_array_new_typed(worker, ptr::null(), cap, out) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_push(
    worker: *mut OSWorker,
    arr_slot: usize,
    elem: *const Value,
) {
    let w = unsafe { &mut *worker };
    let arr = w.get_root(arr_slot);
    let val = if elem.is_null() {
        Value::NULL
    } else {
        unsafe { *elem }
    };
    unsafe { crate::ops::array_push(w, arr, val) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_new_typed(
    worker: *mut OSWorker,
    key_ty: *const Value,
    val_ty: *const Value,
    cap: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let k_ty = unsafe { read_type_ptr_or_unknown(w, key_ty) };
    let v_ty = unsafe { read_type_ptr_or_unknown(w, val_ty) };
    let map_val = w.alloc_map_val(cap, k_ty, v_ty);
    if !out.is_null() {
        unsafe { *out = map_val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_new(
    worker: *mut OSWorker,
    cap: usize,
    out: *mut Value,
) {
    unsafe { baml_native_rt_map_new_typed(worker, ptr::null(), ptr::null(), cap, out) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_set(
    worker: *mut OSWorker,
    map_slot: usize,
    key: *const Value,
    val: *const Value,
) {
    let w = unsafe { &mut *worker };
    if w.has_exception() {
        return;
    }
    let map = w.get_root(map_slot);
    let k = if key.is_null() {
        Value::NULL
    } else {
        unsafe { *key }
    };
    let v = if val.is_null() {
        Value::NULL
    } else {
        unsafe { *val }
    };
    unsafe { crate::ops::map_set(w, map, k, v) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_typed_tuple(
    worker: *mut OSWorker,
    elem_tys: *const Value,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    if elems.is_null() || len == 0 {
        let tup_val = w.alloc_tuple_val(&[]);
        if !out.is_null() {
            unsafe { *out = tup_val };
        }
        return;
    }
    let mark = w.root_mark();
    let val_slice = unsafe { std::slice::from_raw_parts(elems, len) };
    let ty_slice =
        (!elem_tys.is_null()).then(|| unsafe { std::slice::from_raw_parts(elem_tys, len) });
    let mut val_roots = Vec::with_capacity(len);
    for &v in val_slice {
        val_roots.push(w.push_root(v));
    }
    let ty_roots: Option<Vec<usize>> =
        ty_slice.map(|ts| ts.iter().map(|&tv| w.push_root(tv)).collect());
    let unknown_ty = w.sentinels().unknown_type;
    let pairs: Vec<(ThinPtr<TypeObject>, Value)> = (0..len)
        .map(|i| {
            let v = w.get_root(val_roots[i]);
            let ty_ptr = ty_roots
                .as_ref()
                .and_then(|rs| crate::reflect::type_val_to_ptr(w.get_root(rs[i])))
                .unwrap_or(unknown_ty);
            (ty_ptr, v)
        })
        .collect();
    let tup_val = w.alloc_tuple_val(&pairs);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = tup_val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_tuple(
    worker: *mut OSWorker,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    unsafe { baml_native_rt_alloc_typed_tuple(worker, ptr::null(), elems, len, out) };
}

// ============================================================================
// Classes, Enums, and `rust class` Handles
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_instance_by_class(
    worker: *mut OSWorker,
    class_ptr: *const u8,
    fields: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some(nn) = NonNull::new(class_ptr.cast_mut().cast::<()>()) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let cls = unsafe { ThinPtr::<ClassObject>::from_addr(nn) };

    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(len);
    if !fields.is_null() && len > 0 {
        let slice = unsafe { std::slice::from_raw_parts(fields, len) };
        for &v in slice {
            roots.push(w.push_root(v));
        }
    }
    let inst_val = unsafe { w.alloc_instance_val(cls) };
    let raw = value_as_raw_ptr(inst_val);
    let slots = unsafe { instance_slots_ptr(raw) };
    let cls_ref = unsafe { cls.as_ref() };
    let base = usize::from(*cls_ref.type_args());
    let total = base + usize::from(*cls_ref.field_count());
    let no_gc = w.no_gc();
    for (i, &r_idx) in roots.iter().enumerate() {
        if base + i < total {
            let v = w.get_root(r_idx);
            w.heap()
                .store_slot(no_gc, unsafe { &*slots.add(base + i) }, v);
        }
    }
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = inst_val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_rust_class_by_class(
    worker: *mut OSWorker,
    class_ptr: *const u8,
    owned_data: *mut c_void,
    vtable: *const RustPayloadVTable,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let cls = NonNull::new(class_ptr.cast_mut().cast::<()>()).map_or_else(
        || w.runtime().anonymous_rust_class(),
        |nn| unsafe { ThinPtr::<ClassObject>::from_addr(nn) },
    );
    let vt = if vtable.is_null() {
        None
    } else {
        Some(unsafe { &*vtable })
    };
    let payload = unsafe { RustInstanceData::new(owned_data, vt) };
    let ri = unsafe { w.alloc_rust_instance(cls, payload, &[]) };
    let val = unsafe { rust_instance_to_value(ri) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

// ============================================================================
// GC Rooting & Exceptions
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_root_mark(worker: *mut OSWorker) -> usize {
    unsafe { (*worker).root_mark() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_push_root(
    worker: *mut OSWorker,
    val: *const Value,
) -> usize {
    let v = if val.is_null() {
        Value::NULL
    } else {
        unsafe { *val }
    };
    unsafe { (*worker).push_root(v) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_get_root(
    worker: *mut OSWorker,
    slot: usize,
    out: *mut Value,
) {
    let v = unsafe { (*worker).get_root(slot) };
    if !out.is_null() {
        unsafe { *out = v };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_set_root(
    worker: *mut OSWorker,
    slot: usize,
    val: *const Value,
) {
    let v = if val.is_null() {
        Value::NULL
    } else {
        unsafe { *val }
    };
    unsafe { (*worker).set_root(slot, v) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_pop_roots_to(worker: *mut OSWorker, mark: usize) {
    unsafe { (*worker).pop_roots_to(mark) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_set_exception(
    worker: *mut OSWorker,
    val: *const Value,
    is_panic: bool,
) {
    let w = unsafe { &mut *worker };
    let mut v = if val.is_null() {
        Value::NULL
    } else {
        unsafe { *val }
    };
    if is_panic {
        v = v.with_panic();
    }
    w.raise_exception(v);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_throw_panic(
    worker: *mut OSWorker,
    ptr: *const u8,
    len: usize,
) {
    if worker.is_null() {
        return;
    }
    let w = unsafe { &mut *worker };
    let msg = if ptr.is_null() || len == 0 {
        "native Rust panic"
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        std::str::from_utf8(bytes).unwrap_or("native Rust panic (non-UTF-8)")
    };
    w.throw_panic(RtPanic::UserPanic(msg));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_enter_native(worker: *mut OSWorker) {
    unsafe { (*worker).enter_native() };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_exit_native(worker: *mut OSWorker) {
    unsafe { (*worker).exit_native() };
}

// ============================================================================
// Generic Direct-Poll Async Bridge (`//rust:async` & `//rust:gc + //rust:async`)
// ============================================================================

/// Return codes matching `bex2_io_core` and Cranelift's BEP-092 async poll loop.
pub const NATIVE_ASYNC_DONE: u64 = 0;
pub const NATIVE_ASYNC_WAIT: u64 = 1;
pub const NATIVE_ASYNC_THREW: u64 = 2;

type NativeAsyncPollFn = unsafe extern "C" fn(
    fut_ptr: *mut c_void,
    waker_data: *const c_void,
    worker: *mut OSWorker,
    out_val: *mut Value,
) -> u64;

type NativeAsyncDropFn = unsafe extern "C" fn(fut_ptr: *mut c_void);

struct NativeWakeHandle {
    wake_gate: Option<Arc<SchedulerWakeGate>>,
    task: *mut BexTask,
    expected_gen: u32,
}

unsafe impl Send for NativeWakeHandle {}
unsafe impl Sync for NativeWakeHandle {}

impl NativeWakeHandle {
    fn wake_task(&self) {
        if let Some(gate) = &self.wake_gate {
            unsafe { gate.wake_task_from_io(self.task, self.expected_gen) };
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_waker_clone(data: *const c_void) -> *const c_void {
    if !data.is_null() {
        unsafe { Arc::increment_strong_count(data.cast::<NativeWakeHandle>()) };
    }
    data
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_waker_wake(data: *const c_void) {
    if !data.is_null() {
        let handle = unsafe { Arc::from_raw(data.cast::<NativeWakeHandle>()) };
        handle.wake_task();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_waker_wake_by_ref(data: *const c_void) {
    if !data.is_null() {
        let handle = unsafe { &*data.cast::<NativeWakeHandle>() };
        handle.wake_task();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_waker_drop(data: *const c_void) {
    if !data.is_null() {
        unsafe { drop(Arc::from_raw(data.cast::<NativeWakeHandle>())) };
    }
}

struct NativeAsyncOp {
    wake_handle: Arc<NativeWakeHandle>,
    fut_ptr: *mut c_void,
    poll_fn: NativeAsyncPollFn,
    drop_fn: NativeAsyncDropFn,
    /// Task-owned GC root table for `AsyncRoot<'s, M>` handles (`NB-85`).
    roots: Vec<Value>,
    /// Pointer to `&mut (*task).active_async_op` (or `&mut (*worker).ext.active_async_op`
    /// fallback when no `BexTask` is active) for intrusive O(1) link/unlink.
    owner_head: *mut *mut c_void,
    /// Older active `NativeAsyncOp` in the same owner's intrusive chain.
    prev_op: *mut c_void,
}

unsafe fn visit_async_op_roots(head: *mut c_void, visitor: &mut dyn RootVisitor) {
    let mut cur = head;
    while !cur.is_null() {
        let op = unsafe { &mut *cur.cast::<NativeAsyncOp>() };
        for slot in &mut op.roots {
            unsafe { visitor.visit_value(ptr::from_mut(slot), false) };
        }
        cur = op.prev_op;
    }
}

impl NativeAsyncOp {
    /// Unlinks `self` from its owner's intrusive `active_async_op` chain and clears
    /// its `roots` vector. Must be called while the owning worker is in `RUNNING`
    /// (never concurrently with Stop-The-World GC root tracing).
    fn unlink_from_owner(&mut self) {
        let self_ptr = ptr::from_mut(self).cast::<c_void>();
        if !self.owner_head.is_null() {
            unsafe {
                let mut cursor = self.owner_head;
                while !(*cursor).is_null() {
                    if *cursor == self_ptr {
                        *cursor = self.prev_op;
                        break;
                    }
                    let node = (*cursor).cast::<NativeAsyncOp>();
                    cursor = &raw mut (*node).prev_op;
                }
            }
            self.owner_head = ptr::null_mut();
            self.prev_op = ptr::null_mut();
        }
        self.roots.clear();
    }
}

impl Drop for NativeAsyncOp {
    fn drop(&mut self) {
        self.unlink_from_owner();
        if !self.fut_ptr.is_null() {
            let p = std::mem::replace(&mut self.fut_ptr, ptr::null_mut());
            unsafe { (self.drop_fn)(p) };
        }
    }
}

unsafe extern "C" fn baml_native_rt_async_drop_on_worker(
    worker_header: *mut OSWorkerHeader,
    op_ptr: *mut c_void,
) {
    if op_ptr.is_null() {
        return;
    }
    // Unlink from `task.active_async_op` while in `RUNNING` so STW GC can never
    // race with unlinking or freeing `AsyncRootTable`, then drop the Rust future
    // inside `SAFEPOINT_IN_NATIVE` so a slow `Future::drop` cannot stall GC.
    let mut op = unsafe { Box::from_raw(op_ptr.cast::<NativeAsyncOp>()) };
    op.unlink_from_owner();
    if !worker_header.is_null() {
        let worker = unsafe { &mut *worker_header };
        worker.in_native(move || drop(op));
    } else {
        drop(op);
    }
}

static NATIVE_ASYNC_OPS: NativeAsyncOps = NativeAsyncOps {
    poll: baml_native_rt_async_poll,
    drop_op: baml_native_rt_async_drop_on_worker,
};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_start(
    worker: *mut OSWorker,
    fut_ptr: *mut c_void,
    poll_fn: NativeAsyncPollFn,
    drop_fn: NativeAsyncDropFn,
) -> *mut c_void {
    register_async_op_root_visitor(visit_async_op_roots);
    // Ensure `bex2_scheduler`'s naked `baml_rt_async_await` has poll/drop callbacks registered.
    // SAFETY: `NATIVE_ASYNC_OPS` is `'static`.
    unsafe { register_native_async_ops(&raw const NATIVE_ASYNC_OPS) };

    let w = unsafe { &mut *worker };
    let wake_gate = Scheduler::from_worker(w).map(Scheduler::wake_gate);
    let task = w.ext.current_task.cast::<BexTask>();
    let expected_gen = if !task.is_null() {
        unsafe { (*task).generation(Ordering::Acquire) }
    } else {
        0
    };
    let wake_handle = Arc::new(NativeWakeHandle {
        wake_gate,
        task,
        expected_gen,
    });
    let owner_head: *mut *mut c_void = if !task.is_null() {
        unsafe { &raw mut (*task).active_async_op }
    } else {
        &raw mut w.ext.active_async_op
    };
    let prev_op = unsafe { *owner_head };
    let op = Box::new(NativeAsyncOp {
        wake_handle,
        fut_ptr,
        poll_fn,
        drop_fn,
        roots: Vec::new(),
        owner_head,
        prev_op,
    });
    let op_ptr = Box::into_raw(op).cast::<c_void>();
    unsafe { *owner_head = op_ptr };
    op_ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_set_fut(op_ptr: *mut c_void, fut_ptr: *mut c_void) {
    if !op_ptr.is_null() {
        let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
        op.fut_ptr = fut_ptr;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_root_push(
    op_ptr: *mut c_void,
    val: *const Value,
) -> u32 {
    assert!(!op_ptr.is_null(), "null NativeAsyncOp in async_root_push");
    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    let v = if val.is_null() {
        Value::NULL
    } else {
        unsafe { *val }
    };
    let slot = u32::try_from(op.roots.len()).expect("AsyncRootTable slot overflow (> u32::MAX)");
    op.roots.push(v);
    slot
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_root_get(
    op_ptr: *mut c_void,
    slot: u32,
    out: *mut Value,
) {
    assert!(!op_ptr.is_null(), "null NativeAsyncOp in async_root_get");
    let op = unsafe { &*op_ptr.cast::<NativeAsyncOp>() };
    let v = op.roots[slot as usize];
    if !out.is_null() {
        unsafe { *out = v };
    }
}

/// Stores an immediate synchronous completion result for `Bep092CallAbi::Async`
/// into `worker.ext.async_fast_result` and returns null (`op_ptr == null`) so
/// compiled code bypasses `baml_rt_async_await` and `SwitchFrame` entirely.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_set_async_fast_result(
    worker: *mut OSWorker,
    val: *const Value,
) -> *mut c_void {
    if !worker.is_null() && !val.is_null() {
        // SAFETY: Valid `OSWorker` and `Value` pointer from synchronous fast-path shim.
        let w = unsafe { &mut *worker };
        w.ext.async_fast_result = unsafe { *val };
    }
    ptr::null_mut()
}

/// Returns `1` if the active `BexTask` on `worker` currently has its cancellation
/// flag set, `0` otherwise. Used by optimistic non-blocking fast paths so cancelled
/// tasks defer cleanly to `baml_rt_async_await` (which honors `shield { ... }`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_task_is_cancelled(worker: *mut OSWorker) -> u8 {
    if worker.is_null() {
        return 0;
    }
    // SAFETY: Valid `OSWorker`; `current_task` is either null or the active `BexTask`.
    let w = unsafe { &*worker };
    let task = w.ext.current_task.cast::<BexTask>();
    if task.is_null() {
        0
    } else {
        // SAFETY: `task` is currently executing on this `OSWorker`.
        u8::from(unsafe { (*task).is_cancelled() })
    }
}

// ============================================================================
// Process-Wide Singleton IoPollerOps & NetWaitOps Hooks (Shared Across Staticlibs)
// ============================================================================

/// Registers the process-wide [`IoPollerOps`] vtable and singleton `state` pointer.
/// Returns `1` if newly registered, `0` if already registered.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_register_io_poller(
    ops: *const IoPollerOps,
    state: *mut c_void,
) -> u8 {
    // SAFETY: Caller guarantees `ops` is `'static` and `state` is valid for process lifetime.
    u8::from(unsafe { register_io_poller_raw(ops, state) })
}

/// Returns the process-wide singleton `IoPollerOps` state pointer (null if unregistered).
///
/// Shared across all linked `libstd_*.a` staticlibs so `std_net`, `std_http`,
/// `std_ws`, and `std_process` all share ONE `BexNetPoller` instance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_io_poller_state() -> *mut c_void {
    io_poller_state()
}

/// Atomically returns the existing singleton `IoPollerOps` state or initializes it
/// once via `init_fn` while registering `ops`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_io_poller_get_or_init(
    init_fn: unsafe extern "C" fn() -> *mut c_void,
    ops: *const IoPollerOps,
) -> *mut c_void {
    // SAFETY: Caller guarantees `init_fn` returns a valid singleton state and `ops` is `'static`.
    unsafe { get_or_init_io_poller(init_fn, ops) }
}

/// Registers the process-wide [`NetWaitOps`] hooks used by naked `baml_rt_net_wait`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_register_net_wait_ops(ops: *const NetWaitOps) {
    // SAFETY: Caller guarantees `ops` is `'static`.
    unsafe { register_net_wait_ops(ops) };
}

static GLOBAL_BLOCKING_POOL: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static GLOBAL_BLOCKING_POOL_INIT_LOCK: Mutex<()> = Mutex::new(());

/// Atomically returns the process-wide singleton `bex2_blocking::BlockingPool`
/// pointer or initializes it once via `init_fn`.
///
/// Shared across all linked `libstd_*.a` staticlibs (`std_fs`, `std_net`,
/// `std_io`, `std_http`, etc.) so a compiled BAML binary creates **at most one**
/// `BlockingPool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_blocking_pool_get_or_init(
    init_fn: unsafe extern "C" fn() -> *mut c_void,
) -> *mut c_void {
    let existing = GLOBAL_BLOCKING_POOL.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    let _g = GLOBAL_BLOCKING_POOL_INIT_LOCK.lock().unwrap();
    let existing = GLOBAL_BLOCKING_POOL.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    // SAFETY: Caller guarantees `init_fn` returns a valid `'static` singleton pointer.
    let state = unsafe { init_fn() };
    GLOBAL_BLOCKING_POOL.store(state, Ordering::Release);
    state
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_poll(
    worker_header: *mut OSWorkerHeader,
    op_ptr: *mut c_void,
    out_value: *mut Value,
) -> u64 {
    if worker_header.is_null() || op_ptr.is_null() {
        if !out_value.is_null() {
            unsafe { *out_value = Value::NULL };
        }
        return NATIVE_ASYNC_DONE;
    }

    let worker = unsafe { &mut *worker_header };
    let task = worker.ext.current_task.cast::<BexTask>();
    if !task.is_null() {
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
    }

    let (waker_data, poll_fn, fut_ptr) = {
        let op = unsafe { &*op_ptr.cast::<NativeAsyncOp>() };
        // Borrow `Arc<NativeWakeHandle>` raw pointer for the duration of `poll_fn` (`NB-76`).
        (
            Arc::as_ptr(&op.wake_handle).cast::<c_void>(),
            op.poll_fn,
            op.fut_ptr,
        )
    };

    let status = unsafe { poll_fn(fut_ptr, waker_data, worker, out_value) };
    if status != NATIVE_ASYNC_WAIT {
        let mark = worker.root_mark();
        let out_root = if status == NATIVE_ASYNC_DONE && !out_value.is_null() {
            Some(worker.push_root(unsafe { *out_value }))
        } else {
            None
        };
        // Completed (`DONE` or `THREW`): unlink roots in `RUNNING`, then drop `fut_ptr` in `IN_NATIVE`.
        unsafe { baml_native_rt_async_drop_on_worker(worker_header, op_ptr) };
        if let Some(slot) = out_root {
            unsafe { *out_value = worker.get_root(slot) };
        }
        worker.pop_roots_to(mark);
    }
    status
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_drop(op_ptr: *mut c_void) {
    if !op_ptr.is_null() {
        unsafe { drop(Box::from_raw(op_ptr.cast::<NativeAsyncOp>())) };
    }
}

/// Raises a typed `baml.panics.UserPanic` (`"UNIMPLEMENTED_NATIVE_STDLIB: <name>"`)
/// on `worker` and writes [`Value::NULL`] to `out`. Used by compiled calls to
/// stdlib `rust function`s that are not yet linked or implemented in the native AOT runtime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_unimplemented_native_stdlib(
    worker: *mut OSWorkerHeader,
    name_ptr: *const u8,
    name_len: usize,
    out: *mut Value,
) {
    if !worker.is_null() {
        let w = unsafe { &mut *worker };
        let name = if name_ptr.is_null() || name_len == 0 {
            "<unknown>"
        } else {
            let bytes = unsafe { std::slice::from_raw_parts(name_ptr, name_len) };
            std::str::from_utf8(bytes).unwrap_or("<invalid-utf8>")
        };
        let msg = format!("UNIMPLEMENTED_NATIVE_STDLIB: {name}");
        w.throw_panic(RtPanic::UserPanic(&msg));
    }
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
}
