//! BEP-092 C-ABI runtime hooks exported by `bex2_runtime` and imported by `baml_native_rt`,
//! plus startup static metadata materialization (`baml_rt_init_static_metadata`).

use std::{
    cell::Cell,
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicPtr, AtomicU64, Ordering},
    },
};

use baml_type::{CallLayout, Freshness, Literal, RealizedTy};
use bex2_abi::{
    CompiledFnSymbol, FUTURE_PENDING, OSWorker, OSWorkerHeader, RtPanic, StaticRuntimeTables,
    TAG_OBJ_TYPE, WellKnownClass, array_storage_data_ptr, instance_slots_ptr,
    register_async_op_root_visitor, register_compiled_fn_symbols, register_native_debug_info,
    rust_instance_to_value, value_as_raw_ptr,
};
use bex2_heap::RootVisitor;
use bex2_heap_types::{
    AbiMutPtr, AbiPtr, ArrayObject, BytesObject, ClassObject, EnumObject, FUTURE_CANCELLED,
    FUTURE_READY, FutureObject, MapObject, Object, ObjectHeader, ObjectLayout, RustInstanceData,
    RustPayloadVTable, StartedCall, ThinArc, ThinPtr, TypeHead, TypeObject, Value,
};
use bex2_scheduler::{
    BexTask, IoPollerOps, NativeAsyncOps, NetWaitOps, Scheduler, SchedulerWakeGate,
    future_mark_observed, future_status, get_or_init_io_poller, io_poller_state,
    register_io_poller_raw, register_native_async_ops, register_net_wait_ops,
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
pub static baml_abi_v8_ee761b45: u8 = 0;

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
    let (wk, prog_addr) = {
        // The generated pointer tables are shared by every runtime that loads
        // this module. Publish exactly one materialization before using them.
        let mut inited = INITIALIZED_STATIC_META
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(&(_, wk, prog_addr)) = inited.iter().find(|(k, _, _)| *k == init_key) {
            (wk, prog_addr)
        } else {
            let meta_slice = unsafe { std::slice::from_raw_parts(meta_ptr, meta_len) };
            let fn_slice = if fn_ptrs.is_null() || fn_ptr_count == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(fn_ptrs, fn_ptr_count) }
            };
            let program =
                Box::new(unsafe { materialize_static_metadata(meta_slice, fn_slice, &*tables) });
            let wk = program.well_known();
            let prog_addr = std::ptr::from_ref::<MaterializedProgram>(&*program) as usize;
            MATERIALIZED_PROGRAMS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(AnchoredProgram(program));
            inited.push((init_key, wk, prog_addr));
            (wk, prog_addr)
        }
    };
    install_well_known(worker, wk, prog_addr);
}

/// Registers the static `.rodata` [`CompiledFnSymbol`] table emitted by
/// `baml_cranelift` for lock-free, async-signal-safe crash backtrace
/// symbolication and cross-platform `baml.errors.StackTrace` capture.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_register_fn_symbols(
    entries: *const CompiledFnSymbol,
    count: usize,
) {
    if entries.is_null() || count == 0 {
        return;
    }
    // SAFETY: `entries` points to `count` static `.rodata` `CompiledFnSymbol`
    // records whose `name_ptr` slices live in static `.rodata` for `'static`.
    let slice = unsafe { std::slice::from_raw_parts(entries, count) };
    unsafe { register_compiled_fn_symbols(slice) };
}

/// Registers the static `.rodata.__baml_debug_info` Borsh payload emitted by
/// `baml_cranelift` alongside `__baml_fn_symtab` for accurate source-file,
/// line-number, and inline-scope `baml.errors.StackTrace` capture.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_register_debug_info(
    entries: *const CompiledFnSymbol,
    count: usize,
    debug_ptr: *const u8,
    debug_len: usize,
) {
    if entries.is_null() || count == 0 || debug_ptr.is_null() || debug_len == 0 {
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts(entries, count) };
    let bytes = unsafe { std::slice::from_raw_parts(debug_ptr, debug_len) };
    register_native_debug_info(slice, bytes);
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

/// Returns 0 if there is not enough memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_bytes_alloc_zeroed(
    worker: *mut OSWorker,
    len: usize,
    out: *mut Value,
) -> u8 {
    let w = unsafe { &mut *worker };
    let Some(arc) = ThinArc::try_zeroed(len) else {
        return 0;
    };
    unsafe { *out = w.alloc_bytes_arc_val(arc) };
    1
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

/// `kind`: `0=unknown, 1=null, 2=bool, 3=int, 4=float, 5=string, 6=uint8array, 7=bigint, 8=type, 9=never, 10=json`.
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
            9 => {
                let never = crate::reflect::alloc_type_val(w, RealizedTy::Never);
                unsafe { *out = never };
                return;
            }
            10 => crate::reflect::program_of(w)
                .and_then(|program| program.well_known().json_alias_type)
                .unwrap_or(s.unknown_type),
            11 => crate::reflect::program_of(w)
                .and_then(|program| program.well_known().toml_item_alias_type)
                .unwrap_or(s.unknown_type),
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

/// Writes the type whose only value is the string, int or bool in root `slot`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_literal(
    worker: *mut OSWorker,
    slot: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let value = w.get_root(slot);
    let literal = if let Some(value) = value.as_int() {
        Literal::Int(value)
    } else if let Some(value) = value.as_boolean() {
        Literal::Bool(value)
    } else {
        let text = crate::reflect::read_string_arg(value);
        Literal::String(text.expect("a literal is a string, int or bool"))
    };
    let ty = RealizedTy::Literal(literal, Freshness::Regular);
    unsafe { *out = crate::reflect::alloc_type_val(w, ty) };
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
pub unsafe extern "C" fn baml_native_rt_array_new_typed(
    worker: *mut OSWorker,
    elem_ty: *const Value,
    cap: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let r_ty = (!elem_ty.is_null()).then(|| w.push_root(unsafe { *elem_ty }));
    let elem_ty_ptr = r_ty
        .and_then(|r| crate::reflect::type_val_to_ptr(w.get_root(r)))
        .unwrap_or_else(|| w.sentinels().unknown_type);
    let arr_val = w.alloc_array_val(cap, elem_ty_ptr);
    w.pop_roots_to(mark);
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

/// Inserts `elem` before position `idx`, or at the end if `idx` is the length.
/// Returns `0` if `idx` is larger than that.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_insert(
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
    let inserted = i64::try_from(idx)
        .is_ok_and(|idx| unsafe { crate::ops::array_try_insert(w, arr, *elem, idx) }.is_ok());
    u8::from(inserted)
}

/// Removes the element at `idx` and writes it to `out`. Returns `0` if there is none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_remove(
    worker: *mut OSWorker,
    arr_slot: usize,
    idx: usize,
    out: *mut Value,
) -> u8 {
    let w = unsafe { &mut *worker };
    let arr = w.get_root(arr_slot);
    let removed = i64::try_from(idx)
        .ok()
        .and_then(|idx| unsafe { crate::ops::array_try_remove_at(w, arr, idx) });
    let Some(val) = removed else {
        return 0;
    };
    unsafe { *out = val };
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_clear(worker: *mut OSWorker, arr_slot: usize) {
    let w = unsafe { &mut *worker };
    let arr = w.get_root(arr_slot);
    unsafe { crate::ops::array_clear(w, arr) };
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
    let mark = w.root_mark();
    let r_kty = (!key_ty.is_null()).then(|| w.push_root(unsafe { *key_ty }));
    let r_vty = (!val_ty.is_null()).then(|| w.push_root(unsafe { *val_ty }));
    let unknown_ty = w.sentinels().unknown_type;
    let k_ty_ptr = r_kty
        .and_then(|r| crate::reflect::type_val_to_ptr(w.get_root(r)))
        .unwrap_or(unknown_ty);
    let v_ty_ptr = r_vty
        .and_then(|r| crate::reflect::type_val_to_ptr(w.get_root(r)))
        .unwrap_or(unknown_ty);
    let map_val = w.alloc_map_val(cap, k_ty_ptr, v_ty_ptr);
    w.pop_roots_to(mark);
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

/// Looks up a string key in the map `map`. Never lets the collector run.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_get_str(
    map: *const Value,
    key: *const u8,
    key_len: usize,
    out: *mut Value,
) -> u8 {
    let map = unsafe { *map };
    if unsafe { raw_value_layout(map) } != Some(ObjectLayout::Map) {
        return 0;
    }
    // SAFETY: The caller passes the parts of a `&str`.
    let key = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(key, key_len)) };
    let Some(val) = (unsafe { crate::ops::map_get_str(value_as_raw_ptr(map).cast(), key) }) else {
        return 0;
    };
    unsafe { *out = val };
    1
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
    let hash = match unsafe { crate::ops::hash_value(w, w.get_root(r_key)) } {
        Ok(hash) => hash,
        Err(message) => {
            w.pop_roots_to(mark);
            crate::reflect::throw_user_panic(w, &message);
            return 0;
        }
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
        crate::reflect::throw_user_panic(
            w,
            "this map key has its own `equals`, which Rust cannot call",
        );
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

/// Allocates an object of Rust class `class` that owns `data`. The type in
/// `ty_slot`, unless that is `usize::MAX`, gives a generic class its arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_rust_object(
    worker: *mut OSWorker,
    class: *const u8,
    ty_slot: usize,
    data: *mut c_void,
    vtable: *const RustPayloadVTable,
    out: *mut Value,
) {
    fn args_of(ty: &RealizedTy<TypeHead>, class: *const u8) -> Option<&[RealizedTy<TypeHead>]> {
        match ty {
            RealizedTy::Class(head, args) => {
                let is_same = head.declaration().addr().as_ptr().cast::<u8>().cast_const() == class;
                is_same.then_some(args)
            }
            RealizedTy::Union(members) => members.iter().find_map(|ty| args_of(ty, class)),
            _ => None,
        }
    }

    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let args = (ty_slot != usize::MAX)
        .then(|| crate::reflect::read_type_ty(w.get_root(ty_slot)))
        .flatten()
        .and_then(|ty| args_of(&ty, class).map(<[_]>::to_vec))
        .unwrap_or_default();
    let slots: Vec<usize> = args
        .into_iter()
        .map(|arg| {
            let arg = crate::reflect::alloc_type_val(w, arg);
            w.push_root(arg)
        })
        .collect();
    let args: Vec<ThinPtr<TypeObject>> = slots
        .into_iter()
        .filter_map(|slot| crate::reflect::type_val_to_ptr(w.get_root(slot)))
        .collect();
    let class = NonNull::new(class.cast_mut().cast::<()>()).expect("a Rust class");
    unsafe {
        let payload = RustInstanceData::new(data, Some(&*vtable));
        let object = w.alloc_rust_instance(ThinPtr::from_addr(class), payload, &args);
        *out = rust_instance_to_value(object);
    }
    w.pop_roots_to(mark);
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

///
/// With `is_todo`, the panic is a `baml.panics.Todo`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_throw_panic(
    worker: *mut OSWorker,
    ptr: *const u8,
    len: usize,
    is_todo: bool,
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
    w.throw_panic(if is_todo {
        RtPanic::Todo(msg)
    } else {
        RtPanic::UserPanic(msg)
    });
}

/// Creates an instance of the `baml.panics` class with index `class` in
/// [`WellKnownClass`], whose fields are `fields`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_panic(
    worker: *mut OSWorker,
    class: usize,
    fields: *const Value,
    len: usize,
    out: *mut Value,
) {
    let class = WellKnownClass::ALL[class];
    assert!(class.is_panic() && class.field_names().len() == len);
    let fields = unsafe { std::slice::from_raw_parts(fields, len) };
    unsafe { *out = (*worker).alloc_well_known_with_fields(class, fields) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_enter_native(worker: *mut OSWorker) {
    unsafe { (*worker).enter_native() };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_exit_native(worker: *mut OSWorker) {
    unsafe { (*worker).exit_native() };
}

/// Calls `run` on the stack of the worker's thread. For a call from compiled
/// code, which has told the collector where its own frame is.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_on_thread_stack(
    worker: *mut OSWorker,
    run: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
) {
    unsafe { bex2_scheduler::call_on_thread_stack(worker, run, data) };
}

/// Lets the collector run now if it is waiting. May move every heap object.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_allow_gc(worker: *mut OSWorker) {
    unsafe { (*worker).poll_safepoint() };
}

/// Returns `1` if the running task has used its time slice while other work
/// waits, so an async Rust function should return `Pending` once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_should_yield(worker: *mut OSWorker) -> u8 {
    let w = unsafe { &*worker };
    u8::from(Scheduler::from_worker(w).is_some_and(|s| s.worker_should_yield(w)))
}

// ============================================================================
// Generic Direct-Poll Async Bridge (`//rust:async` & `//rust:allow_object_writes + //rust:async`)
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

#[derive(Clone, Copy)]
enum AsyncOpOwner {
    Task(*mut *mut c_void),
    Worker(*mut AbiMutPtr<c_void>),
}

impl AsyncOpOwner {
    #[inline]
    unsafe fn get(self) -> *mut c_void {
        match self {
            Self::Task(p) => unsafe { *p },
            Self::Worker(p) => unsafe { (*p).get() },
        }
    }

    #[inline]
    unsafe fn set(self, val: *mut c_void) {
        match self {
            Self::Task(p) => unsafe { *p = val },
            Self::Worker(p) => unsafe { *p = AbiMutPtr::new(val) },
        }
    }
}

static NEXT_ASYNC_OP_ID: AtomicU64 = AtomicU64::new(1);

struct NativeAsyncOp {
    /// Differs from that of every other operation, finished ones included.
    id: u64,
    wake_handle: Arc<NativeWakeHandle>,
    fut_ptr: *mut c_void,
    poll_fn: NativeAsyncPollFn,
    drop_fn: NativeAsyncDropFn,
    /// Task-owned GC root table for `AsyncRoot<'s, M>` handles (`NB-85`).
    roots: Vec<Value>,
    /// Slots of `roots` that may be used again.
    free_roots: Vec<u32>,
    /// Where the innermost `Baml::scoped` began. Slots before it are not reused,
    /// because the scope only releases what comes after.
    scope_start: u32,
    /// Slots of cancelled calls. Any thread may cancel, so these wait here until
    /// the next call moves them to `free_roots`.
    cancelled_calls: Mutex<Vec<u32>>,
    /// Owning active-op head (`&mut (*task).active_async_op` or `&mut (*worker).ext.active_async_op`).
    owner: Option<AsyncOpOwner>,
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
    fn push_root(&mut self, val: Value) -> u32 {
        if let Some(slot) = self.free_roots.pop_if(|slot| *slot >= self.scope_start) {
            self.roots[slot as usize] = val;
            return slot;
        }
        let slot =
            u32::try_from(self.roots.len()).expect("AsyncRootTable slot overflow (> u32::MAX)");
        self.roots.push(val);
        slot
    }

    fn free_root(&mut self, slot: u32) {
        self.roots[slot as usize] = Value::NULL;
        self.free_roots.push(slot);
    }

    fn free_cancelled_calls(&mut self) {
        let slots = std::mem::take(&mut *self.lock_cancelled_calls());
        for slot in slots {
            self.free_root(slot);
        }
    }

    fn lock_cancelled_calls(&self) -> MutexGuard<'_, Vec<u32>> {
        self.cancelled_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Unlinks `self` from its owner's intrusive `active_async_op` chain and clears
    /// its `roots` vector. Must be called while the owning worker is in `RUNNING`
    /// (never concurrently with Stop-The-World GC root tracing).
    fn unlink_from_owner(&mut self) {
        let self_ptr = ptr::from_mut(self).cast::<c_void>();
        if let Some(owner) = self.owner.take() {
            unsafe {
                let head = owner.get();
                if head == self_ptr {
                    owner.set(self.prev_op);
                } else {
                    let mut cur = head;
                    while !cur.is_null() {
                        let node = cur.cast::<Self>();
                        let next = (*node).prev_op;
                        if next == self_ptr {
                            (*node).prev_op = self.prev_op;
                            break;
                        }
                        cur = next;
                    }
                }
            }
            self.prev_op = ptr::null_mut();
        }
        self.roots.clear();
    }
}

/// Drops the Rust future of an operation that has no owner any more, then the
/// operation. Goes through the pointer because the future may still use the
/// operation, to cancel a call.
unsafe fn destroy_async_op(op: *mut NativeAsyncOp) {
    unsafe {
        let (fut_ptr, drop_fn) = ((*op).fut_ptr, (*op).drop_fn);
        if !fut_ptr.is_null() {
            drop_fn(fut_ptr);
        }
        drop(Box::from_raw(op));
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
    let op = op_ptr.cast::<NativeAsyncOp>();
    unsafe { (*op).unlink_from_owner() };
    if !worker_header.is_null() {
        let worker = unsafe { &mut *worker_header };
        worker.in_native(|| unsafe { destroy_async_op(op) });
        // Scope any deferred panic recorded inside `Future::drop` to this call
        // rather than letting it leak to an unrelated later native call.
        if let Some((kind, msg)) = NATIVE_RT_DEFERRED_PANIC.with(Cell::take)
            && worker.ext.has_exception == 0
        {
            let panic = match kind {
                1 => RtPanic::AllocFailure(&msg),
                _ => RtPanic::UserPanic(&msg),
            };
            worker.throw_panic(panic);
        }
    } else {
        unsafe { destroy_async_op(op) };
        let _ = NATIVE_RT_DEFERRED_PANIC.with(Cell::take);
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
    let owner = if !task.is_null() {
        AsyncOpOwner::Task(unsafe { &raw mut (*task).active_async_op })
    } else {
        AsyncOpOwner::Worker(&raw mut w.ext.active_async_op)
    };
    let prev_op = unsafe { owner.get() };
    let op = Box::new(NativeAsyncOp {
        id: NEXT_ASYNC_OP_ID.fetch_add(1, Ordering::Relaxed),
        wake_handle,
        fut_ptr,
        poll_fn,
        drop_fn,
        roots: Vec::new(),
        free_roots: Vec::new(),
        scope_start: 0,
        cancelled_calls: Mutex::default(),
        owner: Some(owner),
        prev_op,
    });
    let op_ptr = Box::into_raw(op).cast::<c_void>();
    unsafe { owner.set(op_ptr) };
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
    op.push_root(v)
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

/// Begins a scope of root slots and returns where the one around it began.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_scope_begin(op_ptr: *mut c_void) -> u32 {
    assert!(!op_ptr.is_null(), "null NativeAsyncOp in async_scope_begin");
    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    let start = u32::try_from(op.roots.len()).expect("AsyncRootTable slot overflow (> u32::MAX)");
    std::mem::replace(&mut op.scope_start, start)
}

/// Ends the innermost scope and releases its root slots. `outer` is what
/// `baml_native_rt_async_scope_begin` returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_scope_end(op_ptr: *mut c_void, outer: u32) {
    assert!(!op_ptr.is_null(), "null NativeAsyncOp in async_scope_end");
    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    let start = std::mem::replace(&mut op.scope_start, outer);
    op.roots.truncate(start as usize);
    op.free_roots.retain(|&slot| slot < start);
}

/// Releases one root slot of `op_ptr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_root_free(op_ptr: *mut c_void, slot: u32) {
    assert!(!op_ptr.is_null(), "null NativeAsyncOp in async_root_free");
    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    op.free_root(slot);
}

/// Returns a number that no other operation has, or had.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_id(op_ptr: *mut c_void) -> u64 {
    assert!(!op_ptr.is_null(), "null NativeAsyncOp in async_id");
    unsafe { (*op_ptr.cast::<NativeAsyncOp>()).id }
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

static GLOBAL_TOKIO_BRIDGE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static GLOBAL_TOKIO_BRIDGE_INIT_LOCK: Mutex<()> = Mutex::new(());

/// Atomically returns the process-wide singleton `bex2_tokio_compat` runtime
/// pointer or initializes it once via `init_fn` (multi-staticlib safe).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_tokio_bridge_get_or_init(
    init_fn: unsafe extern "C" fn() -> *mut c_void,
) -> *mut c_void {
    let existing = GLOBAL_TOKIO_BRIDGE.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    let _g = GLOBAL_TOKIO_BRIDGE_INIT_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let existing = GLOBAL_TOKIO_BRIDGE.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    // SAFETY: Caller guarantees `init_fn` returns a valid `'static` singleton pointer.
    let state = unsafe { init_fn() };
    GLOBAL_TOKIO_BRIDGE.store(state, Ordering::Release);
    state
}

static GLOBAL_HOST_OPS: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static GLOBAL_HOST_OPS_INIT_LOCK: Mutex<()> = Mutex::new(());

/// Atomically returns the process-wide singleton `baml_native_rt::host` state
/// pointer or initializes it once via `init_fn` so `libbex2_wasm_runtime.a`,
/// `libstd_*.a`, and `libbaml_native_umbrella.a` share one host op table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_host_ops_get_or_init(
    init_fn: unsafe extern "C" fn() -> *mut c_void,
) -> *mut c_void {
    let existing = GLOBAL_HOST_OPS.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    let _g = GLOBAL_HOST_OPS_INIT_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let existing = GLOBAL_HOST_OPS.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    // SAFETY: Caller guarantees `init_fn` returns a valid `'static` singleton pointer.
    let state = unsafe { init_fn() };
    GLOBAL_HOST_OPS.store(state, Ordering::Release);
    state
}

thread_local! {
    /// Active worker context while polling a native async future on this thread.
    /// Hosted in `bex2_runtime` so multi-staticlib builds (`libstd_*.a` +
    /// `libbaml_native_umbrella.a`) share one TLS slot.
    static NATIVE_RT_POLL_CTX: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) };

    /// Deferred panic `(kind, message)` recorded by `baml_native_rt::defer_panic` on this thread.
    /// `kind == 0` is `UserPanic`, `kind == 1` is `AllocFailure`.
    static NATIVE_RT_DEFERRED_PANIC: Cell<Option<(u8, String)>> = const { Cell::new(None) };
}

/// Replaces the current thread's active `baml_native_rt` poll context and returns the previous value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_swap_poll_ctx(new_ctx: *mut c_void) -> *mut c_void {
    NATIVE_RT_POLL_CTX.with(|c| c.replace(new_ctx))
}

/// Reads the current thread's active `baml_native_rt` poll context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_get_poll_ctx() -> *mut c_void {
    NATIVE_RT_POLL_CTX.with(Cell::get)
}

/// Records a deferred panic message (UTF-8 `ptr[..len]`, `kind`: `0 = UserPanic`,
/// `1 = AllocFailure`) for the current native call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_set_deferred_panic(kind: u8, ptr: *const u8, len: usize) {
    let msg = if len == 0 || ptr.is_null() {
        String::new()
    } else {
        // SAFETY: Caller passes valid UTF-8 bytes of length `len`.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    NATIVE_RT_DEFERRED_PANIC.with(|c| c.set(Some((kind, msg))));
}

/// Takes any pending deferred panic without throwing, passing `(kind, ptr, len)` to `sink`.
/// Returns `1` if a deferred panic was pending, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_take_deferred_panic(
    user_data: *mut c_void,
    sink: unsafe extern "C" fn(*mut c_void, u8, *const u8, usize),
) -> u8 {
    let Some((kind, msg)) = NATIVE_RT_DEFERRED_PANIC.with(Cell::take) else {
        return 0;
    };
    // SAFETY: `msg` stays alive for the duration of the synchronous `sink` callback.
    unsafe { sink(user_data, kind, msg.as_ptr(), msg.len()) };
    1
}

/// Drops the exception that the last runtime call raised. Returns 0 if there
/// is none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_drop_exception(worker: *mut OSWorker) -> u8 {
    u8::from(unsafe { (*worker).take_exception() }.is_some())
}

/// Takes any pending deferred panic message and throws it on `worker`.
/// Returns `1` if a deferred panic was pending and thrown, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_take_and_throw_deferred_panic(worker: *mut OSWorker) -> u8 {
    let Some((kind, msg)) = NATIVE_RT_DEFERRED_PANIC.with(Cell::take) else {
        return 0;
    };
    if !worker.is_null() {
        let w = unsafe { &mut *worker };
        let panic = match kind {
            1 => RtPanic::AllocFailure(&msg),
            _ => RtPanic::UserPanic(&msg),
        };
        w.throw_panic(panic);
    }
    1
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
        if status == NATIVE_ASYNC_DONE && worker.ext.has_exception != 0 {
            return NATIVE_ASYNC_THREW;
        }
    }
    status
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_drop(op_ptr: *mut c_void) {
    if !op_ptr.is_null() {
        let op = op_ptr.cast::<NativeAsyncOp>();
        unsafe {
            (*op).unlink_from_owner();
            destroy_async_op(op);
        }
    }
}

// ============================================================================
// GC-Rooted Runtime Type Reflection & Async Call Hooks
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

/// Writes the type of the value in `val_slot`, as `reflect.Type.of_value` gives it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_of(
    worker: *mut OSWorker,
    val_slot: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let ty = crate::reflect::value_concrete_ty(w, w.get_root(val_slot));
    let ty = crate::reflect::alloc_type_val(w, ty.unwrap_or(RealizedTy::Unknown));
    unsafe { *out = ty };
}

/// Writes a part of the type in `ty_slot`: the items of a list (`part` 0), the
/// keys (1) or values (2) of a map, item `index` of a tuple (3), parameter
/// `index` of a function (4) or field `index` of a class (5).
///
/// Looks inside a union for the member that has such a part. There is only one:
/// Rust gets a union with two lists, maps or tuples as `Any`, and can only give
/// back an object that exists. Returns 0 if there is none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_type_part(
    worker: *mut OSWorker,
    ty_slot: usize,
    part: u8,
    index: usize,
    out: *mut Value,
) -> u8 {
    let w = unsafe { &mut *worker };
    let ty = crate::reflect::read_type_ty(w.get_root(ty_slot));
    let Some(found) = ty.and_then(|ty| type_part(w, &ty, part, index)) else {
        return 0;
    };
    let found = crate::reflect::alloc_type_val(w, found);
    unsafe { *out = found };
    1
}

fn type_part(
    w: &OSWorker,
    ty: &RealizedTy<TypeHead>,
    part: u8,
    index: usize,
) -> Option<RealizedTy<TypeHead>> {
    match (ty, part) {
        (RealizedTy::Union(members), _) => {
            members.iter().find_map(|ty| type_part(w, ty, part, index))
        }
        (RealizedTy::List(item), 0) => Some((**item).clone()),
        (RealizedTy::Map { key, .. }, 1) => Some((**key).clone()),
        (RealizedTy::Map { value, .. }, 2) => Some((**value).clone()),
        (RealizedTy::Tuple(items), 3) => items.get(index).cloned(),
        (RealizedTy::Function { params, .. }, 4) => params.get(index).map(|param| param.ty.clone()),
        (RealizedTy::Class(class, args), 5) => {
            let class = crate::reflect::type_context::as_class_ptr(*class)?;
            let field = unsafe { class.as_ref() }.fields().get(index)?;
            Some(crate::ops::substitute_template_ty(w, &field.ty, args))
        }
        _ => None,
    }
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

struct CallWakeCallback {
    wake_fn: unsafe extern "C" fn(*mut c_void),
    drop_fn: unsafe extern "C" fn(*mut c_void),
    ctx: *mut c_void,
}

unsafe impl Send for CallWakeCallback {}
unsafe impl Sync for CallWakeCallback {}

impl CallWakeCallback {
    fn wake(&self) {
        unsafe { (self.wake_fn)(self.ctx) };
    }
}

impl Drop for CallWakeCallback {
    fn drop(&mut self) {
        unsafe { (self.drop_fn)(self.ctx) };
    }
}

/// One-shot callback registered on a called task's `FutureObject` via
/// `WAITER_KIND_CALLBACK`. Runs identically on both native multi-worker and
/// stackless wasm32 with zero stack switching or watcher tasks.
unsafe extern "C" fn call_settled_cb(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: `baml_native_rt_call_start` boxed `CallWakeCallback` and
    // transferred ownership to `register_future_callback` (exactly-once).
    let cb = unsafe { Box::from_raw(ctx.cast::<CallWakeCallback>()) };
    cb.wake();
    drop(cb);
}

/// Starts the BAML callable in root `func_slot` of `op_ptr` with `args`.
///
/// Returns `1` and describes the call in `out`. `wake_fn` runs once when it
/// settles. Returns `0` if the call could not start, and then `out.slot` holds
/// a panic. Takes ownership of `wake_ctx`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn baml_native_rt_call_start(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
    func_slot: u32,
    args: *const Value,
    arg_count: usize,
    out: *mut StartedCall,
    wake_fn: unsafe extern "C" fn(*mut c_void),
    drop_fn: unsafe extern "C" fn(*mut c_void),
    wake_ctx: *mut c_void,
) -> u8 {
    let cb = CallWakeCallback {
        wake_fn,
        drop_fn,
        ctx: wake_ctx,
    };
    let w = unsafe { &mut *worker };
    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    op.free_cancelled_calls();
    let func = op.roots[func_slot as usize];
    let args = if arg_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args, arg_count) }
    };
    let sched = Scheduler::from_worker(w)
        .map(ptr::from_ref)
        .expect("an async Rust function runs on a scheduler");
    let layout = CallLayout::positional(arg_count);
    let prepared = unsafe { crate::reflect::callable::prepare_call_value(w, func, &layout, args) };
    let fut_val = prepared.map_or(Value::NULL, |(entry, prepared)| {
        // SAFETY: Nothing ran since the call was prepared, and `spawn_call`
        // roots the arguments before it allocates.
        unsafe { (*sched).spawn_call(w, entry, prepared.args(), prepared.type_args()) }
    });
    if fut_val.is_null() {
        let (panic, _) = w
            .take_exception()
            .expect("a call that cannot start throws a panic");
        unsafe { (*out).slot = op.push_root(panic) };
        return 0;
    }
    let fut_ptr = value_as_raw_ptr(fut_val).cast::<FutureObject>();
    unsafe {
        *out = StartedCall {
            task: (*fut_ptr).task.load(Ordering::Acquire),
            scheduler: AbiPtr::new(sched.cast::<c_void>()),
            slot: op.push_root(fut_val),
        };
    }

    let cb_ptr = Box::into_raw(Box::new(cb));
    // SAFETY: `fut_ptr` is a live `FutureObject` rooted in `op.roots`.
    // `register_future_callback` invokes `call_settled_cb` exactly once
    // (immediately if it has settled, or upon settlement).
    unsafe {
        (*sched).register_future_callback(fut_ptr, call_settled_cb, cb_ptr.cast::<c_void>());
    }
    1
}

/// Polls the `FutureObject` in root `slot` of `op_ptr`, and replaces it with
/// its result or thrown value once it settles.
/// Returns `0` = Pending, `1` = Ready(Ok), `2` = Ready(Thrown), `3` = Cancelled.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_call_try_poll(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
    slot: u32,
) -> u8 {
    let op = op_ptr.cast::<NativeAsyncOp>();
    let fut_val = unsafe { &(*op).roots }[slot as usize];
    let fut = unsafe { &*value_as_raw_ptr(fut_val).cast::<FutureObject>() };
    let state = unsafe { future_status(fut) };
    if state == FUTURE_PENDING {
        return 0;
    }
    unsafe { future_mark_observed(fut) };
    let mut result = fut.value.get_relaxed();
    if state == FUTURE_CANCELLED && result.is_null() {
        // A task cancelled before it started settles without a panic. This may collect.
        let w = unsafe { &mut *worker };
        (result, _) = w.build_panic_with_cause(RtPanic::Cancelled("task cancelled"), Value::NULL);
    }
    let roots = unsafe { &mut (*op).roots };
    roots[slot as usize] = result;
    match state {
        FUTURE_READY => 1,
        FUTURE_CANCELLED => 3,
        _ => 2,
    }
}

/// Cancels a call started with [`baml_native_rt_call_start`]. Never touches the
/// heap, so a Rust future can call it when it is dropped, in any worker state.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_call_cancel(op_ptr: *mut c_void, call: *const StartedCall) {
    // SAFETY: `call` came from `call_start`, and the scheduler outlives its operations.
    let call = unsafe { &*call };
    let sched = unsafe { &*call.scheduler.get().cast::<Scheduler>() };
    sched.cancel_task(call.task);
    // SAFETY: The future that made the call belongs to the operation, which
    // outlives it.
    let op = unsafe { &*op_ptr.cast::<NativeAsyncOp>() };
    op.lock_cancelled_calls().push(call.slot);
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

// ============================================================================
// OsThread C-ABI Bridge (Shared Process-Wide Across All Staticlibs)
// ============================================================================

/// Spawns a dedicated OS thread with optional UTF-8 `name_ptr[..name_len]` and
/// `stack_size` (0 = default). Returns an owned `Arc<OsThreadHandle>` raw pointer,
/// or null if OS thread creation failed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_spawn(
    name_ptr: *const u8,
    name_len: usize,
    stack_size: usize,
) -> *const c_void {
    let name = if name_ptr.is_null() || name_len == 0 {
        None
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(name_ptr, name_len) };
        std::str::from_utf8(bytes).ok()
    };
    let stack = (stack_size > 0).then_some(stack_size);
    match bex2_scheduler::os_thread::spawn_os_thread(name, stack) {
        Ok(handle) => Arc::into_raw(handle).cast::<c_void>(),
        Err(_) => ptr::null(),
    }
}

/// Returns an owned `Arc<OsThreadHandle>` raw pointer to OS Thread 0 (`MAIN_THREAD`),
/// or null if BAML does not own `main()` (embedded/bridge hosts).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_main() -> *const c_void {
    match bex2_scheduler::os_thread::main_thread() {
        Some(handle) => Arc::into_raw(handle).cast::<c_void>(),
        None => ptr::null(),
    }
}

/// Increments the strong count on an `OsThreadHandle` raw pointer and returns it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_clone(handle: *const c_void) -> *const c_void {
    if handle.is_null() {
        return ptr::null();
    }
    let ptr = handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>();
    // SAFETY: Caller holds a live `Arc<OsThreadHandle>` ref.
    unsafe { Arc::increment_strong_count(ptr) };
    handle
}

/// Decrements the strong count on an `OsThreadHandle` raw pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_drop(handle: *const c_void) {
    if handle.is_null() {
        return;
    }
    let ptr = handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>();
    // SAFETY: Caller transfers one owned `Arc<OsThreadHandle>` ref.
    drop(unsafe { Arc::from_raw(ptr) });
}

/// Returns `1` if the calling OS thread IS `handle`, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_is_current(handle: *const c_void) -> u8 {
    if handle.is_null() {
        return 0;
    }
    // SAFETY: Caller holds a live ref.
    let h = unsafe { &*handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>() };
    u8::from(h.is_current())
}

/// Posts a callback onto `handle`'s FIFO mailbox. Returns `1` if enqueued (ownership
/// of `data` transferred), or `0` if the thread has stopped (caller retains `data`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_post(
    handle: *const c_void,
    run_fn: bex2_scheduler::os_thread::OsThreadCallbackFn,
    drop_fn: bex2_scheduler::os_thread::OsThreadDropFn,
    data: *mut c_void,
) -> u8 {
    if handle.is_null() {
        return 0;
    }
    // SAFETY: Caller holds a live ref and transfers valid `run_fn`/`drop_fn`/`data` ownership.
    let h = unsafe { &*handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>() };
    u8::from(unsafe { h.inner().post_callback(run_fn, drop_fn, data) })
}

/// Atomically claims the active event-loop slot on `handle`.
/// Returns `0` (`Ok`), `1` (`AlreadyInLoop`), or `2` (`ShutDown`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_claim_loop(handle: *const c_void) -> u8 {
    if handle.is_null() {
        return bex2_scheduler::os_thread::CLAIM_LOOP_SHUT_DOWN;
    }
    // SAFETY: Caller holds a live ref.
    let h = unsafe { &*handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>() };
    h.inner().claim_loop()
}

/// Installs the active event loop wake target on `handle`.
/// Returns `1` if the loop is now active, or `0` if shutdown was requested before entry.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_set_active_loop_wake(
    handle: *const c_void,
    wake_fn: Option<bex2_scheduler::os_thread::OsThreadCallbackFn>,
    drop_fn: Option<bex2_scheduler::os_thread::OsThreadDropFn>,
    data: *mut c_void,
) -> u8 {
    if handle.is_null() {
        if let Some(df) = drop_fn {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                df(data);
            }));
        }
        return 0;
    }
    // SAFETY: Caller holds a live ref and transfers valid `wake_fn`/`drop_fn`/`data` ownership.
    let h = unsafe { &*handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>() };
    u8::from(unsafe { h.inner().set_active_loop_wake(wake_fn, drop_fn, data) })
}

/// Restores `handle` from active event-loop mode back to idle mode.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_finish_loop(handle: *const c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: Caller holds a live ref.
    let h = unsafe { &*handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>() };
    h.inner().finish_loop();
}

/// Drains all pending callbacks and ready BAML task slices queued on `handle`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_drain(handle: *const c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: Caller holds a live ref.
    let h = unsafe { &*handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>() };
    h.inner().drain_pending();
}

/// Extracts an owned `Arc<OsThreadHandle>` raw pointer from a BAML `baml.sys.OsThread` `Value`.
/// Returns null if `val` is null or not a `baml.sys.OsThread` instance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_from_raw(val: *const Value) -> *const c_void {
    if val.is_null() {
        return ptr::null();
    }
    let v = unsafe { *val };
    match bex2_scheduler::extract_rust_handle_arc::<bex2_scheduler::os_thread::OsThreadHandle>(v) {
        Some(arc) => Arc::into_raw(arc).cast::<c_void>(),
        None => ptr::null(),
    }
}

/// Allocates a BAML `baml.sys.OsThread` `Value` wrapping a clone of `handle`.
/// If `handle` is null (e.g. `wasm32` single-threaded handle), wraps the runtime's
/// main/fallback `OsThreadHandle`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_to_raw(
    worker: *mut OSWorker,
    handle: *const c_void,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let arc = if !handle.is_null() {
        let ptr = handle.cast::<bex2_scheduler::os_thread::OsThreadHandle>();
        // SAFETY: Caller holds a live `Arc<OsThreadHandle>` ref; increment so we clone without consuming.
        unsafe {
            Arc::increment_strong_count(ptr);
            Some(Arc::from_raw(ptr))
        }
    } else {
        bex2_scheduler::os_thread::main_thread()
            .or_else(|| bex2_scheduler::os_thread::spawn_os_thread(None, None).ok())
    };
    let val = match arc {
        Some(arc) => {
            let cls = Some(
                w.runtime()
                    .resolve_or_synth_well_known(WellKnownClass::OsThread),
            );
            w.alloc_rust_arc(cls, arc)
        }
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns `1` if `val` is a `baml.sys.OsThread` `RustInstanceObject`, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_matches(val: *const Value) -> u8 {
    if val.is_null() {
        return 0;
    }
    let v = unsafe { *val };
    u8::from(
        bex2_scheduler::extract_rust_handle_arc::<bex2_scheduler::os_thread::OsThreadHandle>(v)
            .is_some(),
    )
}

/// Writes the runtime `TypeObject` for `baml.sys.OsThread` to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_os_thread_type_object(
    worker: *mut OSWorker,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let cls = w
        .runtime()
        .resolve_or_synth_well_known(WellKnownClass::OsThread);
    let head = unsafe { TypeHead::new(*cls.as_ref().type_tag(), cls.cast::<Object>()) };
    let val = crate::reflect::alloc_type_val(w, RealizedTy::Class(head, Box::new([])));
    if !out.is_null() {
        unsafe { *out = val };
    }
}
