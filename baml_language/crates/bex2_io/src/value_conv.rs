//! Heap value extraction and zero-copy BAML value allocation helpers for `bex2_io`.
//!
//! All `extract_*` helpers copy/clone inputs into owned Rust types (`String`,
//! `Arc<[u8]>`, `Arc<Handle>`) synchronously inside `baml_io_*_start` so ZERO
//! garbage-collected pointers ever live inside a boxed `Future`.

use std::{ffi::c_void, ptr, sync::Arc};

use bex2_heap::{EXTERNAL_STRING_THRESHOLD, OSWorker};
use bex2_heap_types::{
    layout::MAP_BUCKET_EMPTY,
    object::{
        ArrayObject, ArrayStorageObject, BytesObject, ClassObject, ExternalStringObject,
        InstanceObject, MapEntriesObject, MapIndexObject, MapObject, StringObject,
        StringSliceObject,
    },
    value::{Value, atomic_load_value_relaxed, atomic_store_value_pub, fnv1a_27, tag},
};
use bex2_scheduler::snapshot_array_len_and_storage;

/// Reads the UTF-8 byte slice of a `STRING`, `STRING_SLICE`, or `EXTERNAL_STRING` value.
#[inline]
pub unsafe fn read_string_bytes<'a>(val: Value) -> Option<&'a [u8]> {
    match val.type_id() {
        tag::STRING => {
            let ptr = val.as_ptr_unchecked().cast::<StringObject>();
            if ptr.is_null() {
                return None;
            }
            let len = unsafe { (*ptr).byte_len };
            if len == 0 {
                Some(&[])
            } else {
                Some(unsafe { std::slice::from_raw_parts(StringObject::data_ptr(ptr), len) })
            }
        }
        tag::EXTERNAL_STRING => {
            let ptr = val.as_ptr_unchecked().cast::<ExternalStringObject>();
            if ptr.is_null() {
                return None;
            }
            let len = unsafe { (*ptr).byte_len };
            let data = unsafe { (*ptr).data_ptr };
            if len == 0 || data.is_null() {
                Some(&[])
            } else {
                Some(unsafe { std::slice::from_raw_parts(data, len) })
            }
        }
        tag::STRING_SLICE => {
            let slice = val.as_ptr_unchecked().cast::<StringSliceObject>();
            if slice.is_null() {
                return None;
            }
            let len = unsafe { (*slice).byte_len };
            if len == 0 {
                return Some(&[]);
            }
            let parent = unsafe { (*slice).parent };
            let off = unsafe { (*slice).byte_offset };
            Some(unsafe {
                std::slice::from_raw_parts(StringObject::data_ptr(parent).add(off), len)
            })
        }
        _ => None,
    }
}

/// Extracts an owned `String` from a BAML string value.
pub fn extract_string(val: Value) -> Option<String> {
    let bytes = unsafe { read_string_bytes(val)? };
    std::str::from_utf8(bytes).ok().map(str::to_string)
}

/// Extracts an owned `Arc<[u8]>` from a `BytesObject` (`uint8array`) or string value.
///
/// For non-empty `BytesObject`s backed by an off-heap `Arc<[u8]>`, copies into a
/// standalone `Arc<[u8]>` safely without touching the GC backing header.
pub fn extract_bytes_arc(val: Value) -> Option<Arc<[u8]>> {
    match val.type_id() {
        tag::BYTES => {
            let b = val.as_ptr_unchecked().cast::<BytesObject>();
            if b.is_null() {
                return Some(Arc::from(&[][..]));
            }
            let len = unsafe { (*b).len };
            let data = unsafe { (*b).data_ptr };
            if len == 0 || data.is_null() {
                Some(Arc::from(&[][..]))
            } else {
                let slice = unsafe { std::slice::from_raw_parts(data, len) };
                Some(Arc::from(slice))
            }
        }
        tag::STRING | tag::STRING_SLICE | tag::EXTERNAL_STRING => {
            let bytes = unsafe { read_string_bytes(val)? };
            Some(Arc::from(bytes))
        }
        _ => None,
    }
}

/// Extracts a `Vec<String>` from a BAML `string[]` `ArrayObject`.
pub fn extract_string_array(val: Value) -> Vec<String> {
    let mut out = Vec::new();
    if val.type_id() != tag::ARRAY || val.as_ptr_unchecked().is_null() {
        return out;
    }
    let arr = val.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
    if len == 0 || storage.is_null() {
        return out;
    }
    let data = unsafe { ArrayStorageObject::data_ptr(storage) };
    out.reserve(len);
    for i in 0..len {
        let elem = unsafe { atomic_load_value_relaxed(data.add(i)) };
        if let Some(s) = extract_string(elem) {
            out.push(s);
        }
    }
    out
}

/// Extracts `(key, value)` string pairs from a BAML `map<string, string>`.
pub fn extract_string_map(val: Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if val.type_id() != tag::MAP || val.as_ptr_unchecked().is_null() {
        return out;
    }
    let map = val.as_ptr_unchecked().cast::<MapObject>();
    let used = unsafe { (*map).used };
    let entries_ptr = unsafe { (*map).entries };
    if used == 0 || entries_ptr.is_null() {
        return out;
    }
    let entries = unsafe { MapEntriesObject::entries_ptr(entries_ptr) };
    out.reserve(used);
    for i in 0..used {
        let entry = unsafe { &*entries.add(i) };
        if entry.occupied == 0 {
            continue;
        }
        let k = unsafe { atomic_load_value_relaxed(&raw const entry.key) };
        let v = unsafe { atomic_load_value_relaxed(&raw const entry.val) };
        if let (Some(ks), Some(vs)) = (extract_string(k), extract_string(v)) {
            out.push((ks, vs));
        }
    }
    out
}

/// Extracts `(key, Option<String>)` pairs from a BAML `map<string, string?>`.
pub fn extract_optional_string_map(val: Value) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    if val.type_id() != tag::MAP || val.as_ptr_unchecked().is_null() {
        return out;
    }
    let map = val.as_ptr_unchecked().cast::<MapObject>();
    let used = unsafe { (*map).used };
    let entries_ptr = unsafe { (*map).entries };
    if used == 0 || entries_ptr.is_null() {
        return out;
    }
    let entries = unsafe { MapEntriesObject::entries_ptr(entries_ptr) };
    out.reserve(used);
    for i in 0..used {
        let entry = unsafe { &*entries.add(i) };
        if entry.occupied == 0 {
            continue;
        }
        let k = unsafe { atomic_load_value_relaxed(&raw const entry.key) };
        let v = unsafe { atomic_load_value_relaxed(&raw const entry.val) };
        if let Some(ks) = extract_string(k) {
            let opt_v = if v.is_null() { None } else { extract_string(v) };
            out.push((ks, opt_v));
        }
    }
    out
}

/// Reads slot `idx` from an `InstanceObject`, returning `Value::NULL` if out of bounds.
#[inline]
pub fn read_instance_slot(val: Value, idx: usize) -> Value {
    if val.type_id() != tag::INSTANCE || val.as_ptr_unchecked().is_null() {
        return Value::NULL;
    }
    let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
    let slot_count = unsafe { (*(*inst).class).slot_count() };
    if idx >= slot_count {
        return Value::NULL;
    }
    let slots = unsafe { InstanceObject::slots_ptr(inst) };
    unsafe { atomic_load_value_relaxed(slots.add(idx)) }
}

/// Allocates a UTF-8 BAML string from an owned `String` with zero semi-space
/// byte copying for strings `>= EXTERNAL_STRING_THRESHOLD` (4 KiB) via
/// [`ExternalStringObject`].
pub fn alloc_owned_string(worker: &mut OSWorker, s: String) -> Value {
    if s.len() >= EXTERNAL_STRING_THRESHOLD {
        let arc: Arc<[u8]> = Arc::from(s.into_bytes().into_boxed_slice());
        worker.alloc_external_string_from_arc(arc)
    } else {
        worker.alloc_inline_string(s.as_bytes())
    }
}

/// Allocates a UTF-8 BAML string directly from an owned `Arc<[u8]>` using
/// [`ExternalStringObject`] (zero-copy!).
pub fn alloc_external_utf8(worker: &mut OSWorker, bytes: Arc<[u8]>) -> Value {
    if bytes.is_empty() {
        return worker.alloc_inline_string(&[]);
    }
    worker.alloc_external_string_from_arc(bytes)
}

/// Allocates an [`bex2_heap_types::object::OwnedObject`] wrapping `Arc<T>` with an automatic drop hook.
pub fn alloc_owned_arc<T>(worker: &mut OSWorker, arc: Arc<T>) -> Value {
    let raw = Box::into_raw(Box::new(arc)).cast::<c_void>();
    worker.alloc_owned(raw, Some(drop_boxed_arc::<T>))
}

/// Drop hook for `OwnedObject`s holding a boxed `Arc<T>`.
pub unsafe extern "C" fn drop_boxed_arc<T>(data: *mut c_void) {
    if !data.is_null() {
        unsafe { drop(Box::from_raw(data.cast::<Arc<T>>())) };
    }
}

/// Allocates a wrapper `InstanceObject` of `class` with `handle_val` stored in slot 0.
pub unsafe fn alloc_wrapper_instance(
    worker: &mut OSWorker,
    class: *const ClassObject,
    handle_val: Value,
) -> Value {
    if class.is_null() {
        return handle_val;
    }
    let mark = worker.root_mark();
    let r_handle = worker.push_root(handle_val);
    let inst_val = unsafe { worker.alloc_instance(class) };
    let cur_handle = worker.get_root(r_handle);
    worker.pop_roots_to(mark);

    let inst = inst_val.as_ptr_unchecked().cast::<InstanceObject>();
    let slots = unsafe { InstanceObject::slots_ptr(inst) };
    unsafe {
        if (*(*inst).class).slot_count() >= 1 {
            atomic_store_value_pub(slots.add(0), cur_handle);
        }
    }
    inst_val
}

/// Allocates a fresh BAML `map<string, string>` (`MapObject`) populated with `entries`,
/// deduplicating duplicate keys (last value wins, matching `Map.set` semantics).
///
/// Layout and hashing (`u64::from(fnv1a_27(key_bytes))`) match `bex2_runtime::ops::MapObject`
/// exactly so `baml_rt_map_get` / `baml_rt_map_has` / `baml_rt_map_keys` operate on it seamlessly.
pub fn alloc_string_map(worker: &mut OSWorker, entries: Vec<(String, String)>) -> Value {
    // Deduplicate keys preserving first-seen order (last value wins).
    let mut dedup: Vec<(String, String)> = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        if let Some(existing) = dedup.iter_mut().find(|(ek, _)| ek == &k) {
            existing.1 = v;
        } else {
            dedup.push((k, v));
        }
    }

    let count = dedup.len();
    let initial_cap = if count == 0 {
        0
    } else {
        count.next_power_of_two().max(4)
    };
    let map_val = worker.alloc_map(initial_cap, ptr::null(), ptr::null());
    if count == 0 {
        return map_val;
    }

    let mark = worker.root_mark();
    let r_map = worker.push_root(map_val);

    for (idx, (k_str, v_str)) in dedup.into_iter().enumerate() {
        let hash = u64::from(fnv1a_27(k_str.as_bytes()));
        let k_val = alloc_owned_string(worker, k_str);
        let r_k = worker.push_root(k_val);
        let v_val = alloc_owned_string(worker, v_str);
        let cur_k = worker.get_root(r_k);
        worker.pop_roots_to(r_k);

        let cur_map = worker.get_root(r_map);
        let map_ptr = cur_map.as_ptr_unchecked().cast::<MapObject>();
        unsafe {
            let entries_obj = (*map_ptr).entries;
            let entry = MapEntriesObject::entries_ptr(entries_obj).add(idx);
            (*entry).occupied = 1;
            (*entry).hash = hash;
            atomic_store_value_pub(&raw mut (*entry).key, cur_k);
            atomic_store_value_pub(&raw mut (*entry).val, v_val);

            let index_obj = (*map_ptr).index;
            let bucket_count = (*index_obj).bucket_count;
            let mask = bucket_count - 1;
            let buckets = MapIndexObject::buckets_ptr(index_obj);
            #[allow(clippy::cast_possible_truncation)]
            let mut bucket = (hash as usize) & mask;
            loop {
                if *buckets.add(bucket) == MAP_BUCKET_EMPTY {
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        *buckets.add(bucket) = idx as i32;
                    }
                    break;
                }
                bucket = (bucket + 1) & mask;
            }
        }
    }

    let final_map = worker.get_root(r_map);
    let map_ptr = final_map.as_ptr_unchecked().cast::<MapObject>();
    unsafe {
        (*map_ptr).len = count;
        (*map_ptr).used = count;
    }
    worker.pop_roots_to(mark);
    final_map
}
