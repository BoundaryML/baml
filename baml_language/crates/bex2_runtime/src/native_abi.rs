//! BEP-092 C-ABI runtime hooks exported by `bex2_runtime` and imported by `baml_native_rt`,
//! plus startup static metadata materialization (`baml_rt_init_static_metadata`).

use std::{
    collections::HashMap,
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU32, Ordering},
    },
    task::{Context, RawWaker, RawWakerVTable, Waker},
};

use baml_heap2::MaterializedProgram;
use baml_heap2_types::{
    ArrayObject, ArrayStorageObject, BytesObject, ClassObject, EnumObject, EnumVariantObject,
    InstanceObject, MapEntriesObject, MapObject, OSWorkerHeader, RustInstanceObject,
    StaticRuntimeTables, ThinPtr, TupleObject, Value, atomic_load_value_relaxed, tag,
};
use baml_type::QualifiedTypeName;
use bex2_heap::{OSWorker, read_string_bytes};
use bex2_scheduler::{BexTask, Scheduler, SchedulerWakeGate, snapshot_array_len_and_storage};

// ============================================================================
// Static Metadata Materialization & Class / Enum Registries
// ============================================================================

type ClassRegistryMap = HashMap<(String, String), ThinPtr<ClassObject>>;
type EnumRegistryMap = HashMap<(String, String), ThinPtr<EnumObject>>;

static MATERIALIZED_PROGRAMS: Mutex<Vec<MaterializedProgram>> = Mutex::new(Vec::new());
static INITIALIZED_STATIC_META: Mutex<Vec<(usize, usize, usize, usize)>> = Mutex::new(Vec::new());
static CLASS_REGISTRY: RwLock<Option<ClassRegistryMap>> = RwLock::new(None);
static ENUM_REGISTRY: RwLock<Option<EnumRegistryMap>> = RwLock::new(None);

/// Static `.rodata` descriptor entry for registering classes by `(pkg, dotted_name)`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeTypeEntry {
    pub pkg_ptr: *const u8,
    pub pkg_len: usize,
    /// Full package-relative dotted name (e.g. `"Point"` or `"math.Counter"`).
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub class_ptr: Option<ThinPtr<ClassObject>>,
}

#[inline]
fn dotted_from_qtn(qtn: &QualifiedTypeName) -> String {
    let ns = qtn.namespace();
    if ns.is_empty() {
        qtn.name().as_str().to_owned()
    } else {
        let mut s = String::new();
        for seg in ns {
            s.push_str(seg.as_str());
            s.push('.');
        }
        s.push_str(qtn.name().as_str());
        s
    }
}

pub(crate) fn lookup_class(pkg: &str, name: &str) -> Option<ThinPtr<ClassObject>> {
    let guard = CLASS_REGISTRY.read().ok()?;
    let map = guard.as_ref()?;
    map.get(&(pkg.to_owned(), name.to_owned())).copied()
}

pub(crate) fn lookup_enum(pkg: &str, name: &str) -> Option<ThinPtr<EnumObject>> {
    let guard = ENUM_REGISTRY.read().ok()?;
    let map = guard.as_ref()?;
    map.get(&(pkg.to_owned(), name.to_owned())).copied()
}

pub(crate) fn lookup_class_by_qtn(qtn: &QualifiedTypeName) -> Option<ThinPtr<ClassObject>> {
    lookup_class(qtn.package().as_str(), &dotted_from_qtn(qtn))
}

pub(crate) fn lookup_enum_by_qtn(qtn: &QualifiedTypeName) -> Option<ThinPtr<EnumObject>> {
    lookup_enum(qtn.package().as_str(), &dotted_from_qtn(qtn))
}

/// Registers a single [`ClassObject`] in the global lookup map (useful in tests).
pub fn register_class(pkg: &str, name: &str, cls: ThinPtr<ClassObject>) {
    if let Ok(mut guard) = CLASS_REGISTRY.write() {
        guard
            .get_or_insert_with(HashMap::new)
            .insert((pkg.to_owned(), name.to_owned()), cls);
    }
}

/// Registers a single [`EnumObject`] in the global lookup map (useful in tests).
pub fn register_enum(pkg: &str, name: &str, en: ThinPtr<EnumObject>) {
    if let Ok(mut guard) = ENUM_REGISTRY.write() {
        guard
            .get_or_insert_with(HashMap::new)
            .insert((pkg.to_owned(), name.to_owned()), en);
    }
}

/// Decodes Borsh-encoded static program metadata, materializes its `'static`
/// [`baml_heap2_types::PackageArena`], populates `tables`, and registers every
/// class and enum in `native_abi`'s lookup maps.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_init_static_metadata(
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
    if let Ok(mut inited) = INITIALIZED_STATIC_META.lock() {
        if inited.contains(&init_key) {
            return;
        }
        inited.push(init_key);
    }
    let meta_slice = unsafe { std::slice::from_raw_parts(meta_ptr, meta_len) };
    let fn_slice = if fn_ptrs.is_null() || fn_ptr_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(fn_ptrs, fn_ptr_count) }
    };
    let program =
        unsafe { baml_heap2::materialize_static_metadata(meta_slice, fn_slice, &*tables) };

    if let Ok(mut cls_guard) = CLASS_REGISTRY.write() {
        let map = cls_guard.get_or_insert_with(HashMap::new);
        for &cls_ptr in program.classes() {
            let cls_ref = unsafe { cls_ptr.as_ref() };
            let pkg_name = match *cls_ref.package() {
                Some(p) => (*unsafe { p.as_ref() }.claimed_name).to_owned(),
                None => String::new(),
            };
            let dotted = match cls_ref.namespace_path() {
                Some(ns) if !ns.is_empty() => format!("{ns}.{}", cls_ref.name()),
                _ => cls_ref.name().to_string(),
            };
            map.insert((pkg_name, dotted), cls_ptr);
        }
    }

    if let Ok(mut enum_guard) = ENUM_REGISTRY.write() {
        let map = enum_guard.get_or_insert_with(HashMap::new);
        for &enum_ptr in program.enums() {
            let enum_ref = unsafe { enum_ptr.as_ref() };
            let pkg_name = match *enum_ref.package() {
                Some(p) => (*unsafe { p.as_ref() }.claimed_name).to_owned(),
                None => String::new(),
            };
            let dotted = match enum_ref.namespace_path() {
                Some(ns) if !ns.is_empty() => format!("{ns}.{}", enum_ref.name()),
                _ => enum_ref.name().to_string(),
            };
            map.insert((pkg_name, dotted), enum_ptr);
        }
    }

    if let Ok(mut programs) = MATERIALIZED_PROGRAMS.lock() {
        programs.push(program);
    }
}

/// Looks up a registered [`ClassObject`] by `(pkg, dotted_name)`. Returns `None` (null) if not found.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_lookup_class(
    pkg_ptr: *const u8,
    pkg_len: usize,
    name_ptr: *const u8,
    name_len: usize,
) -> Option<ThinPtr<ClassObject>> {
    let pkg = if pkg_ptr.is_null() || pkg_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(pkg_ptr, pkg_len) }).unwrap_or("")
    };
    let name = if name_ptr.is_null() || name_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(name_ptr, name_len) }).unwrap_or("")
    };
    lookup_class(pkg, name)
}

/// Looks up a registered [`EnumObject`] by `(pkg, dotted_name)`. Returns `None` (null) if not found.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_lookup_enum(
    pkg_ptr: *const u8,
    pkg_len: usize,
    name_ptr: *const u8,
    name_len: usize,
) -> Option<ThinPtr<EnumObject>> {
    let pkg = if pkg_ptr.is_null() || pkg_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(pkg_ptr, pkg_len) }).unwrap_or("")
    };
    let name = if name_ptr.is_null() || name_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(name_ptr, name_len) }).unwrap_or("")
    };
    lookup_enum(pkg, name)
}

/// Registers compiled [`ClassObject`]s in the lookup map by `(pkg, dotted_name)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_register_classes(
    table: *const NativeTypeEntry,
    count: usize,
) {
    let mut map = HashMap::with_capacity(count);
    if !table.is_null() && count > 0 {
        let entries = unsafe { std::slice::from_raw_parts(table, count) };
        for entry in entries {
            let Some(cls_ptr) = entry.class_ptr else {
                continue;
            };
            let pkg = if entry.pkg_ptr.is_null() || entry.pkg_len == 0 {
                String::new()
            } else {
                let bytes = unsafe { std::slice::from_raw_parts(entry.pkg_ptr, entry.pkg_len) };
                String::from_utf8_lossy(bytes).into_owned()
            };
            let name = if entry.name_ptr.is_null() || entry.name_len == 0 {
                String::new()
            } else {
                let bytes = unsafe { std::slice::from_raw_parts(entry.name_ptr, entry.name_len) };
                String::from_utf8_lossy(bytes).into_owned()
            };
            map.insert((pkg, name), cls_ptr);
        }
    }
    if let Ok(mut guard) = CLASS_REGISTRY.write() {
        *guard = Some(map);
    }
}

// ============================================================================
// Strings & Bytes
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_str_view(
    val: *const Value,
    out_ptr: *mut *const u8,
    out_len: *mut usize,
) {
    let slice = if val.is_null() {
        &[]
    } else {
        unsafe { read_string_bytes(*val) }.unwrap_or(&[])
    };
    unsafe {
        if !out_ptr.is_null() {
            *out_ptr = slice.as_ptr();
        }
        if !out_len.is_null() {
            *out_len = slice.len();
        }
    }
}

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
    let val = w.alloc_string(s);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_bytes_view(
    val: *const Value,
    out_ptr: *mut *const u8,
    out_len: *mut usize,
) {
    let slice: &[u8] = if val.is_null() {
        &[]
    } else {
        let v = unsafe { *val };
        if v.type_id() == tag::BYTES && !v.as_ptr_unchecked().is_null() {
            let b = unsafe { &*v.as_ptr_unchecked().cast::<BytesObject>() };
            b.as_slice()
        } else {
            &[]
        }
    };
    unsafe {
        if !out_ptr.is_null() {
            *out_ptr = slice.as_ptr();
        }
        if !out_len.is_null() {
            *out_len = slice.len();
        }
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
    let val = w.alloc_bytes(bytes);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

// ============================================================================
// Arrays, Maps, Tuples
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_len(val: *const Value) -> usize {
    if val.is_null() {
        return 0;
    }
    let v = unsafe { *val };
    if v.type_id() != tag::ARRAY || v.as_ptr_unchecked().is_null() {
        return 0;
    }
    let arr = v.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(arr) };
    len
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_array_get(val: *const Value, idx: usize, out: *mut Value) {
    let mut res = Value::NULL;
    if !val.is_null() {
        let v = unsafe { *val };
        if v.type_id() == tag::ARRAY && !v.as_ptr_unchecked().is_null() {
            let arr = v.as_ptr_unchecked().cast::<ArrayObject>();
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if idx < len
                && let Some(st) = storage
            {
                let data =
                    unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
                res = unsafe { (*data.add(idx)).get_relaxed() };
            }
        }
    }
    if !out.is_null() {
        unsafe { *out = res };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_array(
    worker: *mut OSWorker,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(len);
    if !elems.is_null() && len > 0 {
        let slice = unsafe { std::slice::from_raw_parts(elems, len) };
        for &v in slice {
            roots.push(w.push_root(v));
        }
    }
    let arr_val = w.alloc_array(len, None);
    let arr_obj = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
    if len > 0
        && let Some(st_ptr) = unsafe { (*arr_obj).ptr }
    {
        let dst = unsafe { ArrayStorageObject::data_ptr_raw(st_ptr.addr().as_ptr().cast::<u8>()) };
        for (i, &r_idx) in roots.iter().enumerate() {
            let v = w.get_root(r_idx);
            unsafe { (*dst.add(i)).store_pub(v) };
        }
        unsafe {
            (*arr_obj).len = len as u64;
        }
    }
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = arr_val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_len(val: *const Value) -> usize {
    if val.is_null() {
        return 0;
    }
    let v = unsafe { *val };
    if v.type_id() != tag::MAP || v.as_ptr_unchecked().is_null() {
        return 0;
    }
    let map = v.as_ptr_unchecked().cast::<MapObject>();
    unsafe { (*map).len as usize }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_map_entry(
    val: *const Value,
    idx: usize,
    out_k: *mut Value,
    out_v: *mut Value,
) {
    let mut k = Value::NULL;
    let mut v_out = Value::NULL;
    if !val.is_null() {
        let v = unsafe { *val };
        if v.type_id() == tag::MAP && !v.as_ptr_unchecked().is_null() {
            let map = v.as_ptr_unchecked().cast::<MapObject>();
            if let Some(entries_ptr) = unsafe { (*map).entries } {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
                let used = (unsafe { (*map).used } as usize).min(cap);
                let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
                let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };
                let mut seen = 0usize;
                for i in 0..used {
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h != 0 {
                        if seen == idx {
                            let rec = unsafe { &*records.add(i) };
                            k = rec.key.get_relaxed();
                            v_out = rec.value.get_relaxed();
                            break;
                        }
                        seen += 1;
                    }
                }
            }
        }
    }
    unsafe {
        if !out_k.is_null() {
            *out_k = k;
        }
        if !out_v.is_null() {
            *out_v = v_out;
        }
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
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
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
    let map_val = w.alloc_map(len, None, None);
    let r_map = w.push_root(map_val);
    for i in 0..len {
        let cur_map = w.get_root(r_map);
        let k = w.get_root(k_roots[i]);
        let v = w.get_root(v_roots[i]);
        unsafe { crate::ops::map_set(w, cur_map, k, v) };
    }
    let final_map = w.get_root(r_map);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = final_map };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_tuple_get(val: *const Value, idx: usize, out: *mut Value) {
    let mut res = Value::NULL;
    if !val.is_null() {
        let v = unsafe { *val };
        if v.type_id() == tag::TUPLE && !v.as_ptr_unchecked().is_null() {
            let raw = v.as_ptr_unchecked();
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            if idx < len {
                let slots = unsafe { TupleObject::data_ptr_raw(raw) };
                res = unsafe { atomic_load_value_relaxed(&raw const (*slots.add(idx)).value) };
            }
        }
    }
    if !out.is_null() {
        unsafe { *out = res };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_tuple(
    worker: *mut OSWorker,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let slice = if elems.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(elems, len) }
    };
    let tup_val = w.alloc_tuple(slice);
    if !out.is_null() {
        unsafe { *out = tup_val };
    }
}

// ============================================================================
// Classes, Enums, and `rust class` Handles
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_enum_discriminant(val: *const Value) -> i64 {
    if val.is_null() {
        return 0;
    }
    let v = unsafe { *val };
    if v.type_id() == tag::ENUM_VARIANT && !v.as_ptr_unchecked().is_null() {
        let ev = v.as_ptr_unchecked().cast::<EnumVariantObject>();
        i64::from(unsafe { (*ev).index })
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_enum(
    _worker: *mut OSWorker,
    pkg_ptr: *const u8,
    pkg_len: usize,
    name_ptr: *const u8,
    name_len: usize,
    discriminant: i64,
    out: *mut Value,
) {
    let pkg = if pkg_ptr.is_null() || pkg_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(pkg_ptr, pkg_len) }).unwrap_or("")
    };
    let name = if name_ptr.is_null() || name_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(name_ptr, name_len) }).unwrap_or("")
    };
    let mut val = Value::NULL;
    if let Some(en) = lookup_enum(pkg, name) {
        let variants = unsafe { en.as_ref().variants() };
        if let Ok(idx) = usize::try_from(discriminant)
            && idx < variants.len()
        {
            let ev_ptr = variants[idx];
            val = Value::from_ptr(tag::ENUM_VARIANT, ev_ptr.addr().as_ptr().cast::<u8>());
        }
    }
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_instance_get_field(
    val: *const Value,
    field_idx: usize,
    out: *mut Value,
) {
    let mut res = Value::NULL;
    if !val.is_null() {
        let v = unsafe { *val };
        if v.type_id() == tag::INSTANCE && !v.as_ptr_unchecked().is_null() {
            let raw = v.as_ptr_unchecked();
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let inst_ref = unsafe { inst.as_ref() };
            let type_args = usize::from(*inst_ref.type_args());
            let total = type_args + usize::from(*inst_ref.fields());
            let slot_idx = type_args + field_idx;
            if slot_idx < total {
                let slots = unsafe { InstanceObject::slots_ptr_raw(raw) };
                res = unsafe { (*slots.add(slot_idx)).get_relaxed() };
            }
        }
    }
    if !out.is_null() {
        unsafe { *out = res };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_instance(
    worker: *mut OSWorker,
    pkg_ptr: *const u8,
    pkg_len: usize,
    name_ptr: *const u8,
    name_len: usize,
    fields: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let pkg = if pkg_ptr.is_null() || pkg_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(pkg_ptr, pkg_len) }).unwrap_or("")
    };
    let name = if name_ptr.is_null() || name_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(name_ptr, name_len) }).unwrap_or("")
    };
    let Some(cls) = lookup_class(pkg, name) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };

    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(len);
    if !fields.is_null() && len > 0 {
        let slice = unsafe { std::slice::from_raw_parts(fields, len) };
        for &v in slice {
            roots.push(w.push_root(v));
        }
    }
    let inst_val = unsafe { w.alloc_instance(cls) };
    let raw = inst_val.as_ptr_unchecked();
    let slots = unsafe { InstanceObject::slots_ptr_raw(raw) };
    let cls_ref = unsafe { cls.as_ref() };
    let base = usize::from(*cls_ref.type_args());
    let total = cls_ref.slot_count();
    for (i, &r_idx) in roots.iter().enumerate() {
        if base + i < total {
            let v = w.get_root(r_idx);
            unsafe { (*slots.add(base + i)).store_pub(v) };
        }
    }
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = inst_val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_alloc_rust_class(
    worker: *mut OSWorker,
    pkg_ptr: *const u8,
    pkg_len: usize,
    name_ptr: *const u8,
    name_len: usize,
    owned_data: *mut c_void,
    drop_fn: unsafe extern "C" fn(*mut c_void),
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let pkg = if pkg_ptr.is_null() || pkg_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(pkg_ptr, pkg_len) }).unwrap_or("")
    };
    let name = if name_ptr.is_null() || name_len == 0 {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(name_ptr, name_len) }).unwrap_or("")
    };
    let cls = lookup_class(pkg, name);
    let val = unsafe { w.alloc_rust_instance(cls, owned_data, Some(drop_fn), &[]) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_rust_class_ptr(val: *const Value) -> *const c_void {
    if val.is_null() {
        return ptr::null();
    }
    let v = unsafe { *val };
    if v.type_id() == tag::RUST_INSTANCE && !v.as_ptr_unchecked().is_null() {
        let raw = v.as_ptr_unchecked();
        let inst =
            unsafe { ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
        unsafe { inst.as_ref().payload().data.cast_const() }
    } else {
        ptr::null()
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
    w.set_exception(v);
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

/// Return codes matching `bex2_io::ASYNC_POLL_*` and Cranelift's poll loop.
pub const NATIVE_ASYNC_DONE: u64 = 0;
pub const NATIVE_ASYNC_WAIT: u64 = 1;
pub const NATIVE_ASYNC_THREW: u64 = 2;

type NativeAsyncPollFn = unsafe extern "C" fn(
    fut_ptr: *mut c_void,
    waker_cx: *mut c_void,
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

struct NativeTaskWaker;

impl NativeTaskWaker {
    const VTABLE: RawWakerVTable = RawWakerVTable::new(
        Self::raw_clone,
        Self::raw_wake,
        Self::raw_wake_by_ref,
        Self::raw_drop,
    );

    fn from_handle(handle: &Arc<NativeWakeHandle>) -> Waker {
        let raw = Arc::into_raw(Arc::clone(handle)).cast::<()>();
        unsafe { Waker::from_raw(RawWaker::new(raw, &Self::VTABLE)) }
    }

    unsafe fn raw_clone(data: *const ()) -> RawWaker {
        unsafe { Arc::increment_strong_count(data.cast::<NativeWakeHandle>()) };
        RawWaker::new(data, &Self::VTABLE)
    }

    unsafe fn raw_wake(data: *const ()) {
        let handle = unsafe { Arc::from_raw(data.cast::<NativeWakeHandle>()) };
        handle.wake_task();
    }

    unsafe fn raw_wake_by_ref(data: *const ()) {
        let handle = unsafe { &*data.cast::<NativeWakeHandle>() };
        handle.wake_task();
    }

    unsafe fn raw_drop(data: *const ()) {
        unsafe { drop(Arc::from_raw(data.cast::<NativeWakeHandle>())) };
    }
}

struct NativeAsyncOp {
    wake_handle: Arc<NativeWakeHandle>,
    fut_ptr: *mut c_void,
    poll_fn: NativeAsyncPollFn,
    drop_fn: NativeAsyncDropFn,
}

impl Drop for NativeAsyncOp {
    fn drop(&mut self) {
        if !self.fut_ptr.is_null() {
            let p = std::mem::replace(&mut self.fut_ptr, ptr::null_mut());
            unsafe { (self.drop_fn)(p) };
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_start(
    worker: *mut OSWorker,
    fut_ptr: *mut c_void,
    poll_fn: NativeAsyncPollFn,
    drop_fn: NativeAsyncDropFn,
) -> *mut c_void {
    let w = unsafe { &*worker };
    let wake_gate = Scheduler::from_worker(w).map(Scheduler::wake_gate);
    let task = w.header.current_task.cast::<BexTask>();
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
    let op = Box::new(NativeAsyncOp {
        wake_handle,
        fut_ptr,
        poll_fn,
        drop_fn,
    });
    Box::into_raw(op).cast::<c_void>()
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

    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let task = worker.header.current_task.cast::<BexTask>();
    if !task.is_null() {
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
    }

    let op = unsafe { &mut *op_ptr.cast::<NativeAsyncOp>() };
    let waker = NativeTaskWaker::from_handle(&op.wake_handle);
    let mut cx = Context::from_waker(&waker);
    let cx_ptr = (&raw mut cx).cast::<c_void>();

    let status = unsafe { (op.poll_fn)(op.fut_ptr, cx_ptr, worker, out_value) };
    if status != NATIVE_ASYNC_WAIT {
        // Completed (`DONE` or `THREW`): drop `NativeAsyncOp` (which calls `drop_fn`).
        unsafe { drop(Box::from_raw(op_ptr.cast::<NativeAsyncOp>())) };
    }
    status
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_async_drop(op_ptr: *mut c_void) {
    if !op_ptr.is_null() {
        unsafe { drop(Box::from_raw(op_ptr.cast::<NativeAsyncOp>())) };
    }
}

/// Raises a runtime panic (`"UNIMPLEMENTED_NATIVE_STDLIB: <name>"`) on `worker`
/// and returns [`Value::NULL`]. Used by compiled calls to stdlib `rust function`s
/// that are not yet linked or implemented in the native AOT runtime.
#[unsafe(no_mangle)]
#[allow(improper_ctypes_definitions)]
pub unsafe extern "C" fn baml_rt_unimplemented_native_stdlib(
    worker: *mut OSWorkerHeader,
    name_ptr: *const u8,
    name_len: usize,
) -> Value {
    if !worker.is_null() {
        let w = unsafe { &mut *worker.cast::<OSWorker>() };
        let name = if name_ptr.is_null() || name_len == 0 {
            "<unknown>"
        } else {
            let bytes = unsafe { std::slice::from_raw_parts(name_ptr, name_len) };
            std::str::from_utf8(bytes).unwrap_or("<invalid-utf8>")
        };
        let msg = format!("UNIMPLEMENTED_NATIVE_STDLIB: {name}");
        let exc = if let Some(cls) = lookup_class("baml", "panics.UserPanic") {
            let mark = w.root_mark();
            let msg_val = w.alloc_string(&msg);
            let r_msg = w.push_root(msg_val);
            let inst = unsafe { w.alloc_instance(cls) };
            let raw = inst.as_ptr_unchecked();
            let cls_ref = unsafe { cls.as_ref() };
            let base = usize::from(*cls_ref.type_args());
            if base < cls_ref.slot_count() {
                let slots = unsafe { InstanceObject::slots_ptr_raw(raw) };
                unsafe { (*slots.add(base)).store_pub(w.get_root(r_msg)) };
            }
            w.pop_roots_to(mark);
            inst.with_panic()
        } else {
            w.alloc_string(&msg).with_panic()
        };
        w.set_exception(exc);
    }
    Value::NULL
}
