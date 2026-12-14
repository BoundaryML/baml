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
    FUTURE_PENDING, OSWorker, OSWorkerHeader, RtPanic, StaticRuntimeTables, TAG_OBJ_TYPE,
    WellKnownClass, array_storage_data_ptr, instance_slots_ptr, register_async_op_root_visitor,
    rust_instance_to_value, value_as_raw_ptr,
};
use bex2_heap::RootVisitor;
use bex2_heap_types::{
    ArrayObject, BytesObject, ClassObject, ClosureObject, EnumObject, FUTURE_CANCELLED,
    FUTURE_ERROR, FUTURE_READY, FutureObject, MapObject, Object, ObjectHeader, ObjectLayout,
    RustInstanceData, RustPayloadVTable, ThinArc, ThinPtr, TypeHead, TypeObject, Value,
};
use bex2_scheduler::{
    BexTask, IoPollerOps, NativeAsyncOps, NetWaitOps, Scheduler, SchedulerWakeGate,
    alloc_rust_task_closure, future_mark_observed, future_status, get_or_init_io_poller,
    io_poller_state, register_io_poller_raw, register_native_async_ops, register_net_wait_ops,
    task_await_future,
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
    // One pass proves ASCII text valid and counts its characters.
    let (s, char_len) = if bytes.is_ascii() {
        // SAFETY: ASCII is UTF-8.
        (unsafe { std::str::from_utf8_unchecked(bytes) }, bytes.len())
    } else {
        let s = std::str::from_utf8(bytes).unwrap_or("");
        (s, s.chars().count())
    };
    let val = w.alloc_string_parts_val(&[s], char_len);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Writes the bytes `start..end` of the string at `src` to `out`, sharing its
/// text where the runtime can. Aborts unless `start..end` lies on character
/// boundaries of the string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_substring(
    worker: *mut OSWorker,
    src: *const Value,
    start: usize,
    end: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = unsafe { crate::ops::alloc_substring(w, *src, start, end) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Writes a `string[]` of `n` byte ranges of the string at `src` to `out`.
/// `bounds` holds `n` `(start, end)` pairs, each as
/// [`baml_native_rt_alloc_substring`] takes them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_substrings(
    worker: *mut OSWorker,
    src: *const Value,
    bounds: *const [usize; 2],
    n: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let bounds = if n == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(bounds, n) }
    };
    let val = unsafe { crate::ops::alloc_substrings(w, *src, bounds) };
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
pub unsafe extern "C" fn baml_native_rt_bytes_alloc_zeroed(
    worker: *mut OSWorker,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let buf = vec![0u8; len];
    let arc = ThinArc::<[u8]>::from(buf.as_slice());
    let val = w.alloc_bytes_arc_val(arc);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[inline]
unsafe fn raw_value_layout(val: Value) -> Option<ObjectLayout> {
    val.as_ptr()
        .map(|p| unsafe { (*p.addr().as_ptr().cast::<ObjectHeader>()).layout })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_bytes_get(
    worker: *mut OSWorker,
    bytes_slot: usize,
    idx: usize,
    out: *mut u8,
) -> u8 {
    let w = unsafe { &*worker };
    let val = w.get_root(bytes_slot);
    if unsafe { raw_value_layout(val) } != Some(ObjectLayout::Bytes) {
        return 0;
    }
    let obj = unsafe { &*value_as_raw_ptr(val).cast::<BytesObject>() };
    let slice = obj.as_atomic_slice();
    let Some(cell) = slice.get(idx) else {
        return 0;
    };
    let byte = cell.load(Ordering::Acquire);
    if !out.is_null() {
        unsafe { *out = byte };
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_bytes_set(
    worker: *mut OSWorker,
    bytes_slot: usize,
    idx: usize,
    byte: u8,
) -> u8 {
    unsafe { baml_native_rt_bytes_write_at(worker, bytes_slot, idx, &raw const byte, 1) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_bytes_write_at(
    worker: *mut OSWorker,
    bytes_slot: usize,
    offset: usize,
    src_ptr: *const u8,
    src_len: usize,
) -> u8 {
    let w = unsafe { &mut *worker };
    let val = w.get_root(bytes_slot);
    if unsafe { raw_value_layout(val) } != Some(ObjectLayout::Bytes) {
        return 0;
    }
    let src = if src_ptr.is_null() || src_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(src_ptr, src_len) }
    };
    let obj = unsafe { crate::ops::lock_container_rooted::<BytesObject>(w, bytes_slot) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let Some(end) = offset.checked_add(src.len()) else {
        unsafe { crate::ops::unlock_container(obj) };
        return 0;
    };
    if end > len {
        unsafe { crate::ops::unlock_container(obj) };
        return 0;
    }
    if src.is_empty() {
        unsafe { crate::ops::unlock_container(obj) };
        return 1;
    }
    let mut old_arc: Option<ThinArc<[u8]>> = None;
    let obj_ref = unsafe { &*obj };
    if unsafe { obj_ref.is_unique_locked() } {
        let dst = &obj_ref.as_atomic_slice()[offset..end];
        for (cell, &b) in dst.iter().zip(src.iter()) {
            cell.store(b, Ordering::Release);
        }
    } else {
        let mut owned = crate::ops::copy_atomic_bytes(obj_ref.as_atomic_slice());
        owned[offset..end].copy_from_slice(src);
        let new_arc = ThinArc::<[u8]>::from(owned.as_slice());
        old_arc = unsafe { obj_ref.swap_arc_locked(new_arc) };
    }
    unsafe { crate::ops::unlock_container(obj) };
    if let Some(old) = old_arc {
        w.heap().retire_cow_bytes(old);
        if w.heap().should_collect_for_external() {
            w.collect_minor(0);
        } else {
            w.poll_safepoint();
        }
    }
    1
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

/// `kind`: `0=unknown, 1=null, 2=bool, 3=int, 4=float, 5=string, 6=uint8array, 7=bigint, 8=type, 9=never`.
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

/// Returns a `TypeObject` `Value` for a non-generic class (`is_enum == false`) or enum (`is_enum == true`) descriptor pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_named(
    worker: *mut OSWorker,
    is_enum: bool,
    desc_ptr: *const u8,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = if let Some(nn) = NonNull::new(desc_ptr.cast_mut().cast::<()>()) {
        let ty = if is_enum {
            let en = unsafe { ThinPtr::<EnumObject>::from_addr(nn) };
            let head = unsafe { TypeHead::new(*en.as_ref().type_tag(), en.cast::<Object>()) };
            RealizedTy::Enum(head)
        } else {
            let cls = unsafe { ThinPtr::<ClassObject>::from_addr(nn) };
            let head = unsafe { TypeHead::new(*cls.as_ref().type_tag(), cls.cast::<Object>()) };
            RealizedTy::Class(head, Box::new([]))
        };
        crate::reflect::alloc_type_val(w, ty)
    } else {
        unsafe { Value::object(TAG_OBJ_TYPE, w.sentinels().unknown_type.cast::<Object>()) }
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns a compound `TypeObject` `Value`: `kind` `0=list`, `1=optional`, `2=map`, `3=tuple`, `4=union`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_compound(
    worker: *mut OSWorker,
    kind: u8,
    args: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let slice = if args.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args, len) }
    };
    let read = |i: usize| {
        slice
            .get(i)
            .and_then(|v| crate::reflect::read_type_ty(*v))
            .unwrap_or(RealizedTy::Unknown)
    };
    let ty = match kind {
        0 => RealizedTy::List(Box::new(read(0))),
        1 => RealizedTy::optional(read(0)),
        2 => RealizedTy::Map {
            key: Box::new(read(0)),
            value: Box::new(read(1)),
        },
        3 => RealizedTy::Tuple((0..slice.len()).map(read).collect()),
        4 => RealizedTy::Union((0..slice.len()).map(read).collect()),
        _ => RealizedTy::Unknown,
    };
    let val = crate::reflect::alloc_type_val(w, ty);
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
pub unsafe extern "C" fn baml_native_rt_array_new(
    worker: *mut OSWorker,
    cap: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let unknown_ty = w.sentinels().unknown_type;
    let arr_val = w.alloc_array_val(cap, unknown_ty);
    if !out.is_null() {
        unsafe { *out = arr_val };
    }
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
pub unsafe extern "C" fn baml_native_rt_array_set(
    worker: *mut OSWorker,
    arr_slot: usize,
    idx: usize,
    elem: *const Value,
) -> u8 {
    let w = unsafe { &mut *worker };
    let arr = w.get_root(arr_slot);
    if unsafe { raw_value_layout(arr) } != Some(ObjectLayout::Array) {
        return 0;
    }
    let val = if elem.is_null() {
        Value::NULL
    } else {
        unsafe { *elem }
    };
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    let obj = unsafe { crate::ops::lock_container_rooted::<ArrayObject>(w, arr_slot) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    if idx >= len {
        unsafe { crate::ops::unlock_container(obj) };
        w.pop_roots_to(mark);
        return 0;
    }
    let st = unsafe { (*obj).ptr };
    let cur_val = w.get_root(r_val);
    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
    unsafe {
        w.heap().store_slot(w.no_gc(), &*data.add(idx), cur_val);
        crate::ops::unlock_container(obj);
    }
    w.pop_roots_to(mark);
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_pop(
    worker: *mut OSWorker,
    arr_slot: usize,
    out: *mut Value,
) -> u8 {
    let w = unsafe { &mut *worker };
    let arr = w.get_root(arr_slot);
    if unsafe { raw_value_layout(arr) } != Some(ObjectLayout::Array) {
        return 0;
    }
    let obj = unsafe { crate::ops::lock_container_rooted::<ArrayObject>(w, arr_slot) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    if len == 0 {
        unsafe { crate::ops::unlock_container(obj) };
        return 0;
    }
    let st = unsafe { (*obj).ptr };
    let popped = unsafe {
        let new_len = len - 1;
        let data = array_storage_data_ptr(st.addr().as_ptr().cast::<u8>());
        let val = (*data.add(new_len)).get_relaxed();
        w.heap()
            .publish_array_len_and_storage(w.no_gc(), obj, new_len, st);
        crate::ops::unlock_container(obj);
        val
    };
    if !out.is_null() {
        unsafe { *out = popped };
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_clear(worker: *mut OSWorker, arr_slot: usize) {
    let w = unsafe { &mut *worker };
    let arr = w.get_root(arr_slot);
    unsafe { crate::ops::array_clear(w, arr) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_new(
    worker: *mut OSWorker,
    cap: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let unknown_ty = w.sentinels().unknown_type;
    let map_val = w.alloc_map_val(cap, unknown_ty, unknown_ty);
    if !out.is_null() {
        unsafe { *out = map_val };
    }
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
pub unsafe extern "C" fn baml_native_rt_map_get(
    worker: *mut OSWorker,
    map_slot: usize,
    key: *const Value,
    out: *mut Value,
) -> u8 {
    let w = unsafe { &mut *worker };
    let map = w.get_root(map_slot);
    if unsafe { raw_value_layout(map) } != Some(ObjectLayout::Map) {
        return 0;
    }
    let k = if key.is_null() {
        Value::NULL
    } else {
        unsafe { *key }
    };
    let mark = w.root_mark();
    let r_key = w.push_root(k);
    let Ok(hash) = (unsafe { crate::ops::hash_value_fast(w, w.get_root(r_key)) }) else {
        w.pop_roots_to(mark);
        return 0;
    };
    let found = unsafe { crate::ops::map_lookup_seqlock_fast(w, map_slot, r_key, hash) };
    w.pop_roots_to(mark);
    match found {
        Ok(Some(v)) => {
            if !out.is_null() {
                unsafe { *out = v };
            }
            1
        }
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_remove(
    worker: *mut OSWorker,
    map_slot: usize,
    key: *const Value,
    out: *mut Value,
) -> u8 {
    let w = unsafe { &mut *worker };
    let map = w.get_root(map_slot);
    if unsafe { raw_value_layout(map) } != Some(ObjectLayout::Map) {
        return 0;
    }
    let k = if key.is_null() {
        Value::NULL
    } else {
        unsafe { *key }
    };
    let mark = w.root_mark();
    let r_key = w.push_root(k);
    let Ok(hash) = (unsafe { crate::ops::hash_value_fast(w, w.get_root(r_key)) }) else {
        w.pop_roots_to(mark);
        return 0;
    };
    let obj = unsafe { crate::ops::lock_container_rooted::<MapObject>(w, map_slot) };
    if unsafe { (*obj).len } == 0 {
        unsafe { crate::ops::unlock_container(obj) };
        w.pop_roots_to(mark);
        return 0;
    }
    let Ok(probe_res) = (unsafe { crate::ops::map_probe_locked(w, obj, w.get_root(r_key), hash) })
    else {
        unsafe { crate::ops::unlock_container(obj) };
        w.pop_roots_to(mark);
        return 0;
    };
    let was_present = probe_res.is_ok();
    let removed = unsafe { crate::ops::map_finish_remove_locked(w, obj, probe_res) };
    w.pop_roots_to(mark);
    if was_present {
        if !out.is_null() {
            unsafe { *out = removed };
        }
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_clear(worker: *mut OSWorker, map_slot: usize) {
    let w = unsafe { &mut *worker };
    let map = w.get_root(map_slot);
    unsafe { crate::ops::map_clear(w, map) };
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
    let vals = if elems.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(elems, len) }
    };
    let tys = (!elem_tys.is_null() && !vals.is_empty())
        .then(|| unsafe { std::slice::from_raw_parts(elem_tys, vals.len()) });
    let unknown_ty = w.sentinels().unknown_type;
    let pairs: Vec<_> = vals
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let ty_ptr = tys
                .and_then(|ts| crate::reflect::type_val_to_ptr(ts[i]))
                .unwrap_or(unknown_ty);
            (ty_ptr, v)
        })
        .collect();
    let tup_val = w.alloc_tuple_val(&pairs);
    if !out.is_null() {
        unsafe { *out = tup_val };
    }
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

// ============================================================================
// GC-Rooted Runtime Type Reflection & Async `call0` Hooks
// ============================================================================

/// Discriminants matching `baml_native_rt::TypeKind`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_kind(worker: *mut OSWorker, ty_slot: usize) -> u8 {
    use baml_type::RealizedTy;

    let w = unsafe { &*worker };
    let val = w.get_root(ty_slot);
    let Some(ty) = crate::reflect::read_type_ty(val) else {
        return 21; // Other
    };
    match crate::reflect::type_context::concrete_base(&ty).as_ref() {
        RealizedTy::Null => 0,
        RealizedTy::Bool => 1,
        RealizedTy::Int => 2,
        RealizedTy::Float => 3,
        RealizedTy::String => 4,
        RealizedTy::Uint8Array => 5,
        RealizedTy::Bigint => 6,
        RealizedTy::Class(..) => 7,
        RealizedTy::Enum(..) => 8,
        RealizedTy::EnumVariant(..) => 9,
        RealizedTy::Interface(..) => 10,
        RealizedTy::List(..) => 11,
        RealizedTy::Map { .. } => 12,
        RealizedTy::Tuple(..) => 13,
        RealizedTy::Union(..) => 14,
        RealizedTy::Function { .. } => 15,
        RealizedTy::Future(..) => 16,
        RealizedTy::Literal(..) => 17,
        RealizedTy::Type => 18,
        RealizedTy::Never => 19,
        RealizedTy::Unknown => 20,
        _ => 21,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_display(
    worker: *mut OSWorker,
    ty_slot: usize,
    user_data: *mut c_void,
    write_fn: unsafe extern "C" fn(*mut c_void, *const u8, usize),
) {
    let w = unsafe { &*worker };
    let val = w.get_root(ty_slot);
    let text = match crate::reflect::read_type_ty(val) {
        Some(ty) => ty.to_string(),
        None => "unknown".to_string(),
    };
    unsafe { write_fn(user_data, text.as_ptr(), text.len()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_value_is_type(
    worker: *mut OSWorker,
    val_slot: usize,
    ty_slot: usize,
) -> u8 {
    let w = unsafe { &mut *worker };
    let val = w.get_root(val_slot);
    let ty_val = w.get_root(ty_slot);
    let Some(ty_ptr) = crate::reflect::type_val_to_ptr(ty_val) else {
        return 0;
    };
    let ok = unsafe { crate::ops::is_type(w, val, ty_ptr.addr().as_ptr().cast::<TypeObject>()) };
    u8::from(ok)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_array_elem(
    worker: *mut OSWorker,
    ty_slot: usize,
    out_slot: *mut usize,
) -> u8 {
    use baml_type::RealizedTy;

    let w = unsafe { &mut *worker };
    let ty_val = w.get_root(ty_slot);
    let Some(ty) = crate::reflect::read_type_ty(ty_val) else {
        return 0;
    };
    let elem_ty = match crate::reflect::type_context::concrete_base(&ty).as_ref() {
        RealizedTy::List(elem) => (**elem).clone(),
        _ => return 0,
    };
    let elem_val = crate::reflect::alloc_type_val(w, elem_ty);
    let slot = w.push_root(elem_val);
    if !out_slot.is_null() {
        unsafe { *out_slot = slot };
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_map_kv(
    worker: *mut OSWorker,
    ty_slot: usize,
    out_k_slot: *mut usize,
    out_v_slot: *mut usize,
) -> u8 {
    use baml_type::RealizedTy;

    let w = unsafe { &mut *worker };
    let ty_val = w.get_root(ty_slot);
    let Some(ty) = crate::reflect::read_type_ty(ty_val) else {
        return 0;
    };
    let (k_ty, v_ty) = match crate::reflect::type_context::concrete_base(&ty).as_ref() {
        RealizedTy::Map { key, value } => ((**key).clone(), (**value).clone()),
        _ => return 0,
    };
    let k_val = crate::reflect::alloc_type_val(w, k_ty);
    let k_slot = w.push_root(k_val);
    let v_val = crate::reflect::alloc_type_val(w, v_ty);
    let v_slot = w.push_root(v_val);
    if !out_k_slot.is_null() {
        unsafe { *out_k_slot = k_slot };
    }
    if !out_v_slot.is_null() {
        unsafe { *out_v_slot = v_slot };
    }
    1
}

struct Call0WakeCallback {
    wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    ctx: *mut c_void,
}

unsafe impl Send for Call0WakeCallback {}
unsafe impl Sync for Call0WakeCallback {}

impl Call0WakeCallback {
    fn wake(&self) {
        if let Some(f) = self.wake_fn {
            unsafe { f(self.ctx) };
        }
    }
}

impl Drop for Call0WakeCallback {
    fn drop(&mut self) {
        if let Some(f) = self.drop_fn {
            unsafe { f(self.ctx) };
        }
    }
}

/// Shielded watcher task that parks on a `call0` child `FutureObject` via
/// `task_await_future` and fires the Rust `Waker` callback once it settles.
unsafe extern "C" fn call0_watcher_trampoline(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker {
    if arg_count == 0 || args.is_null() {
        return worker;
    }
    let clo_val = unsafe { *args };
    if unsafe { raw_value_layout(clo_val) } != Some(ObjectLayout::Closure) {
        return worker;
    }
    let clo = unsafe {
        ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(
            value_as_raw_ptr(clo_val).cast(),
        ))
    };
    let clo_ref = unsafe { clo.as_ref() };
    let captures = clo_ref.captures();
    if captures.len() < 3 {
        return worker;
    }
    let child_cell = unsafe { captures[1].cell };
    let child_fut = unsafe { child_cell.as_ref() }.value.get_relaxed();
    let cb_cell = unsafe { captures[2].cell };
    let cb_addr = unsafe { cb_cell.as_ref() }
        .value
        .get_relaxed()
        .as_int()
        .unwrap_or(0);
    let (w_next, _res) = unsafe { task_await_future(worker, child_fut, true) };
    if unsafe { (*w_next).has_exception() } {
        unsafe { (*w_next).clear_exception() };
    }
    if cb_addr != 0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let cb = unsafe { Box::from_raw(cb_addr as usize as *mut Call0WakeCallback) };
        cb.wake();
        drop(cb);
    }
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    w_next
}

/// Spawns a 0-arg BAML callable rooted at `func_slot` inside `op_ptr`, storing
/// the resulting `FutureObject` in `op_ptr.roots`, writing its slot to `out_fut_slot`,
/// and wiring event-driven wakeup via `(wake_fn, drop_fn, wake_ctx)` when it settles.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_call0_start(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
    func_slot: u32,
    out_fut_slot: *mut u32,
    wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    wake_ctx: *mut c_void,
) -> u8 {
    let cb = Call0WakeCallback {
        wake_fn,
        drop_fn,
        ctx: wake_ctx,
    };
    if worker.is_null() || op_ptr.is_null() {
        return 0;
    }
    let w = unsafe { &mut *worker };
    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    let Some(&func_val) = op.roots.get(func_slot as usize) else {
        return 0;
    };
    let Some(sched) = Scheduler::from_worker(w) else {
        return 0;
    };
    let sched_ptr = ptr::from_ref(sched);
    let fut_val = unsafe { (*sched_ptr).spawn_closure_direct(w, func_val, Value::NULL) };
    if unsafe { raw_value_layout(fut_val) } != Some(ObjectLayout::Future) {
        return 0;
    }
    let slot = u32::try_from(op.roots.len()).expect("AsyncRootTable slot overflow (> u32::MAX)");
    op.roots.push(fut_val);
    if !out_fut_slot.is_null() {
        unsafe { *out_fut_slot = slot };
    }
    let fut_ptr = value_as_raw_ptr(fut_val).cast::<FutureObject>();
    if unsafe { future_status(fut_ptr) } != FUTURE_PENDING {
        cb.wake();
        return 1;
    }
    if cb.wake_fn.is_none() {
        return 1;
    }

    let cb_ptr = Box::into_raw(Box::new(cb));
    #[allow(clippy::cast_possible_wrap)]
    let watcher_clo = alloc_rust_task_closure(
        w,
        call0_watcher_trampoline,
        &[op.roots[slot as usize], Value::int(cb_ptr as usize as i64)],
    );
    // Detach watcher from parent cancellation so it always outlives cancellation long enough
    // to observe child settlement and fire the Rust `Waker` callback without leaking `cb`.
    let parent = w.ext.current_task.cast::<BexTask>();
    let prev_shielded = if !parent.is_null() {
        let prev = unsafe { (*parent).shielded_depth };
        unsafe { (*parent).shielded_depth = prev.saturating_add(1) };
        prev
    } else {
        0
    };
    let watcher_fut = unsafe { (*sched_ptr).spawn_closure_direct(w, watcher_clo, Value::NULL) };
    if !parent.is_null() {
        unsafe { (*parent).shielded_depth = prev_shielded };
    }
    if unsafe { raw_value_layout(watcher_fut) } != Some(ObjectLayout::Future) {
        let _cb = unsafe { Box::from_raw(cb_ptr) };
        let live_child = op.roots[slot as usize];
        if unsafe { raw_value_layout(live_child) } == Some(ObjectLayout::Future) {
            let child_ptr = value_as_raw_ptr(live_child).cast::<FutureObject>();
            unsafe { (*sched_ptr).cancel_future(child_ptr) };
        }
        w.clear_exception();
        return 0;
    }
    1
}

/// Polls a spawned `FutureObject` stored at `fut_slot` in `op_ptr.roots`.
/// Returns `0` = Pending, `1` = Ready(Ok), `2` = Ready(Thrown), `3` = Cancelled.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_call_try_poll(
    op_ptr: *mut c_void,
    fut_slot: u32,
    out_result_slot: *mut u32,
) -> u8 {
    if op_ptr.is_null() {
        return 3;
    }
    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    let Some(&fut_val) = op.roots.get(fut_slot as usize) else {
        return 3;
    };
    if unsafe { raw_value_layout(fut_val) } != Some(ObjectLayout::Future) {
        return 3;
    }
    let fut = unsafe { &*value_as_raw_ptr(fut_val).cast::<FutureObject>() };
    let state = unsafe { future_status(fut) };
    match state {
        FUTURE_READY | FUTURE_ERROR => {
            unsafe { future_mark_observed(fut) };
            let val = fut.value.get_relaxed();
            let slot =
                u32::try_from(op.roots.len()).expect("AsyncRootTable slot overflow (> u32::MAX)");
            op.roots.push(val);
            if !out_result_slot.is_null() {
                unsafe { *out_result_slot = slot };
            }
            if state == FUTURE_READY { 1 } else { 2 }
        }
        FUTURE_CANCELLED => {
            unsafe { future_mark_observed(fut) };
            3
        }
        _ => 0,
    }
}

/// Cancels a spawned `FutureObject` stored at `fut_slot` in `op_ptr.roots`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_call_cancel(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
    fut_slot: u32,
) -> u8 {
    if worker.is_null() || op_ptr.is_null() {
        return 0;
    }
    let w = unsafe { &*worker };
    let op = unsafe { &*op_ptr.cast::<NativeAsyncOp>() };
    let Some(&fut_val) = op.roots.get(fut_slot as usize) else {
        return 0;
    };
    if unsafe { raw_value_layout(fut_val) } != Some(ObjectLayout::Future) {
        return 0;
    }
    let Some(sched) = Scheduler::from_worker(w) else {
        return 0;
    };
    let fut = value_as_raw_ptr(fut_val).cast::<FutureObject>();
    u8::from(unsafe { sched.cancel_future(fut) })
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
