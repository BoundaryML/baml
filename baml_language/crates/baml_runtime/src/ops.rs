//! Core runtime operations and cross-platform C-ABI helpers for Cranelift-compiled BAML code:
//! strings, arrays, maps, structural equality, type tests, open-world virtual
//! dispatch, exceptions, and core I/O / environment natives.
//!
//! Every `extern "C"` entrypoint follows the cross-platform scalar convention
//! documented in `baml_runtime_abi`: `Value` inputs are passed as `(hdr: usize, pay: usize)`
//! scalar pairs and `Value` outputs are written to an explicit `out: *mut Value`.

use std::{
    ffi::c_void,
    io::Write,
    ptr,
    sync::atomic::{AtomicU64, Ordering},
};

use baml_runtime_abi::{
    exports::TrampolineFn,
    layout::{MAP_BUCKET_EMPTY, MAP_BUCKET_TOMBSTONE},
    object::{
        ArrayObject, ArrayStorageObject, BytesObject, BytesStorageObject, EnumVariantObject,
        ImplRuleDesc, InstanceObject, InterfaceObject, MapEntriesObject, MapIndexObject, MapObject,
        StringObject, StringSliceObject, TupleObject, TypeKind, TypeObject,
    },
    value::{
        ObjectHeader, Value, atomic_load_value_relaxed, atomic_store_value_pub, fnv1a_27, tag,
    },
};

use crate::mutator::Mutator;

/// Maximum structural recursion depth for equality, formatting, and hashing (cycle guard).
pub const MAX_RECURSION_DEPTH: usize = 128;

// ============================================================================
// String helpers
// ============================================================================

/// Reads a `STRING` or `STRING_SLICE` value's UTF-8 byte slice.
#[inline]
pub unsafe fn read_string_bytes<'a>(val: Value) -> Option<&'a [u8]> {
    match val.type_id() {
        tag::STRING => {
            let ptr = val.as_ptr_unchecked().cast::<StringObject>();
            let len = unsafe { (*ptr).byte_len };
            if len == 0 {
                Some(&[])
            } else {
                Some(unsafe { std::slice::from_raw_parts(StringObject::data_ptr(ptr), len) })
            }
        }
        tag::STRING_SLICE => {
            let slice = val.as_ptr_unchecked().cast::<StringSliceObject>();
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

/// Reads a `STRING` or `STRING_SLICE` value as `&str`.
#[inline]
pub unsafe fn read_str<'a>(val: Value) -> Option<&'a str> {
    let bytes = unsafe { read_string_bytes(val)? };
    std::str::from_utf8(bytes).ok()
}

/// Helper to read a static `(ptr, len)` UTF-8 slice safely.
#[inline]
pub unsafe fn raw_str<'a>(ptr: *const u8, len: usize) -> &'a str {
    if len == 0 || ptr.is_null() {
        ""
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        std::str::from_utf8(bytes).unwrap_or("")
    }
}

/// Returns the non-zero 27-bit hash of `obj`, atomically caching it into bits
/// `32..58` of `(*obj).header` ONLY when `in_heap` is true (never mutating
/// static `.rodata` strings).
pub unsafe fn string_cached_hash(obj: *mut StringObject, in_heap: bool) -> u32 {
    let hdr_atom = unsafe { &*ptr::addr_of!((*obj).header).cast::<AtomicU64>() };
    let mut cur = hdr_atom.load(Ordering::Relaxed);
    #[allow(clippy::cast_possible_truncation)]
    let cached = ObjectHeader(cur as usize).payload_27();
    if cached != 0 {
        return cached;
    }
    let len = unsafe { (*obj).byte_len };
    let bytes = if len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(StringObject::data_ptr(obj), len) }
    };
    let h = fnv1a_27(bytes);
    if in_heap {
        loop {
            #[allow(clippy::cast_possible_truncation)]
            let cur_hdr = ObjectHeader(cur as usize);
            if cur_hdr.payload_27() != 0 {
                break;
            }
            let next = cur_hdr.set_payload_27(h).0 as u64;
            match hdr_atom.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => break,
                Err(observed) => cur = observed,
            }
        }
    }
    h
}

/// Computes a GC-stable 64-bit structural hash for a map key [`Value`].
///
/// Never hashes transient heap addresses: returns `Err` for unhashable object types
/// (instances, arrays, maps, closures, futures, etc.).
pub unsafe fn hash_value(mutator: &Mutator, val: Value) -> Result<u64, String> {
    unsafe { hash_value_depth(mutator, val, 0) }
}

unsafe fn hash_value_depth(mutator: &Mutator, val: Value, depth: usize) -> Result<u64, String> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err("TypeError: maximum recursion depth exceeded while hashing key".to_string());
    }
    match val.type_id() {
        tag::NULL => Ok(0x517c_c1b7_2722_0a95),
        tag::BOOL => Ok(if val.payload.0 != 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            0xbf58_476d_1ce4_e5b9
        }),
        tag::INT => Ok(splitmix64(val.payload.0 as u64)),
        tag::FLOAT => {
            let f = f64::from_bits(val.payload.0 as u64);
            let canonical = if f == 0.0 {
                0.0f64.to_bits()
            } else if f.is_nan() {
                f64::NAN.to_bits()
            } else {
                f.to_bits()
            };
            Ok(splitmix64(canonical))
        }
        tag::STRING => {
            let s = val.as_ptr_unchecked().cast::<StringObject>();
            let in_heap = mutator.heap.space.contains(s as usize);
            Ok(u64::from(unsafe { string_cached_hash(s, in_heap) }))
        }
        tag::STRING_SLICE => {
            let bytes = unsafe { read_string_bytes(val).unwrap_or(&[]) };
            Ok(u64::from(fnv1a_27(bytes)))
        }
        tag::ENUM_VARIANT => {
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            let disc = u64::from(unsafe { (*ev).discriminant });
            let class = unsafe { (*ev).enum_class };
            let class_hash = if class.is_null() {
                0
            } else {
                let name = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
                u64::from(fnv1a_27(name.as_bytes()))
            };
            Ok(splitmix64(disc ^ class_hash.rotate_left(17)))
        }
        tag::BYTES => {
            let b = val.as_ptr_unchecked().cast::<BytesObject>();
            let len = unsafe { (*b).len };
            let bytes = if len == 0 || unsafe { (*b).storage.is_null() } {
                &[]
            } else {
                unsafe {
                    std::slice::from_raw_parts(BytesStorageObject::data_ptr((*b).storage), len)
                }
            };
            Ok(splitmix64(u64::from(fnv1a_27(bytes)) ^ (len as u64)))
        }
        tag::TUPLE => {
            let tup = val.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*tup).len };
            let slots = unsafe { TupleObject::slots_ptr(tup) };
            let mut acc: u64 = 0x9e37_79b9_7f4a_7c15 ^ (len as u64);
            for i in 0..len {
                let elem = unsafe { atomic_load_value_relaxed(slots.add(i)) };
                let eh = unsafe { hash_value_depth(mutator, elem, depth + 1)? };
                acc = splitmix64(acc.rotate_left(13) ^ eh);
            }
            Ok(acc)
        }
        other => Err(format!("TypeError: value with tag {other} is not hashable")),
    }
}

#[inline]
const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Concatenates two BAML strings into a newly allocated `StringObject`.
pub unsafe fn string_concat(m: &mut Mutator, a: Value, b: Value) -> Value {
    let mark = m.root_mark();
    let ra = m.push_root(a);
    let rb = m.push_root(b);

    let len_a = unsafe { read_string_bytes(m.get_root(ra)).map_or(0, <[u8]>::len) };
    let len_b = unsafe { read_string_bytes(m.get_root(rb)).map_or(0, <[u8]>::len) };
    let total = len_a.checked_add(len_b).expect("string length overflow");

    let raw = m.alloc_raw(StringObject::alloc_size(total));
    let dst_obj = raw.cast::<StringObject>();
    unsafe {
        (*dst_obj).header = ObjectHeader::new(tag::STRING);
        (*dst_obj).byte_len = total;
        let dst = StringObject::data_ptr_mut(dst_obj);
        if let Some(sa) = read_string_bytes(m.get_root(ra)) {
            if !sa.is_empty() {
                ptr::copy_nonoverlapping(sa.as_ptr(), dst, sa.len());
            }
        }
        if let Some(sb) = read_string_bytes(m.get_root(rb)) {
            if !sb.is_empty() {
                ptr::copy_nonoverlapping(sb.as_ptr(), dst.add(len_a), sb.len());
            }
        }
    }

    m.pop_roots_to(mark);
    Value::ptr(tag::STRING, raw)
}

/// Returns the UTF-8 character count of a BAML string.
pub unsafe fn string_len(val: Value) -> i64 {
    let s = unsafe { read_str(val).unwrap_or("") };
    #[allow(clippy::cast_possible_wrap)]
    {
        s.chars().count() as i64
    }
}

/// Returns the UTF-8 byte length of a BAML string.
pub unsafe fn string_byte_len(val: Value) -> i64 {
    let b = unsafe { read_string_bytes(val).unwrap_or(&[]) };
    #[allow(clippy::cast_possible_wrap)]
    {
        b.len() as i64
    }
}

/// Slices a BAML string by UTF-8 character indices `[start, end)`.
pub unsafe fn string_slice(m: &mut Mutator, val: Value, start: i64, end: i64) -> Value {
    let Some(s) = (unsafe { read_str(val) }) else {
        return m.alloc_string("");
    };
    let char_count = s.chars().count();
    #[allow(clippy::cast_possible_wrap)]
    let clamp = |idx: i64| -> usize {
        if idx < 0 {
            let shifted = (char_count as i64).saturating_add(idx);
            usize::try_from(shifted).map_or(0, |v| v.min(char_count))
        } else {
            usize::try_from(idx).map_or(char_count, |v| v.min(char_count))
        }
    };
    let c_start = clamp(start);
    let c_end = clamp(end).max(c_start);

    let byte_start = s
        .char_indices()
        .nth(c_start)
        .map_or(s.len(), |(idx, _)| idx);
    let byte_end = s.char_indices().nth(c_end).map_or(s.len(), |(idx, _)| idx);
    let byte_len = byte_end - byte_start;

    match val.type_id() {
        tag::STRING => {
            let parent = val.as_ptr_unchecked().cast::<StringObject>();
            unsafe { m.alloc_string_slice(parent, byte_start, byte_len) }
        }
        tag::STRING_SLICE => {
            let slice = val.as_ptr_unchecked().cast::<StringSliceObject>();
            let root_parent = unsafe { (*slice).parent };
            let root_off = unsafe { (*slice).byte_offset.saturating_add(byte_start) };
            unsafe { m.alloc_string_slice(root_parent, root_off, byte_len) }
        }
        _ => m.alloc_string(""),
    }
}

/// Compares two BAML strings for UTF-8 byte equality.
pub unsafe fn string_eq(a: Value, b: Value) -> bool {
    match (unsafe { read_string_bytes(a) }, unsafe {
        read_string_bytes(b)
    }) {
        (Some(sa), Some(sb)) => sa == sb,
        _ => false,
    }
}

/// Formats any [`Value`] into a human-readable Rust `String`, invoking a class's
/// custom `to_string_fn` when defined. Returns `None` if a custom `to_string_fn`
/// threw an exception on `mutator`. Guarded against cyclic object graphs.
pub unsafe fn format_value_to_string(mutator: &mut Mutator, val: Value) -> Option<String> {
    unsafe { format_value_depth(mutator, val, 0) }
}

unsafe fn format_value_depth(mutator: &mut Mutator, val: Value, depth: usize) -> Option<String> {
    if depth >= MAX_RECURSION_DEPTH {
        return Some("<...>".to_string());
    }
    match val.type_id() {
        tag::NULL => Some("null".to_string()),
        tag::OMITTED => Some("<omitted>".to_string()),
        tag::BOOL => Some(if val.payload.0 != 0 {
            "true".to_string()
        } else {
            "false".to_string()
        }),
        tag::INT => {
            #[allow(clippy::cast_possible_wrap)]
            let n = val.payload.0 as i64;
            Some(n.to_string())
        }
        tag::FLOAT => {
            let f = f64::from_bits(val.payload.0 as u64);
            Some(format_float(f))
        }
        tag::STRING | tag::STRING_SLICE => Some(unsafe { read_str(val).unwrap_or("") }.to_string()),
        tag::ENUM_VARIANT => {
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            let name = unsafe { raw_str((*ev).name_ptr, (*ev).name_len) };
            Some(name.to_string())
        }
        tag::INSTANCE => {
            let mark = mutator.root_mark();
            let r_inst = mutator.push_root(val);
            let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
            let class = unsafe { (*inst).class };
            if let Some(to_str_fn) = unsafe { (*class).to_string_fn } {
                let mut out = Value::NULL;
                let (ih, ip) = mutator.get_root(r_inst).to_parts();
                let m_ptr = ptr::from_mut(mutator).cast::<c_void>();
                unsafe { to_str_fn(m_ptr, ih, ip, &raw mut out) };
                mutator.pop_roots_to(mark);
                if mutator.has_exception() {
                    return None;
                }
                return Some(unsafe { read_str(out).unwrap_or("") }.to_string());
            }

            let class_name = unsafe { raw_str((*class).name_ptr, (*class).name_len) }.to_string();
            let generic_count = unsafe { (*class).generic_count as usize };
            let field_count = unsafe { (*class).field_count as usize };
            let fields_ptr = unsafe { (*class).fields_ptr };

            let mut buf = String::new();
            buf.push_str(&class_name);
            buf.push_str(" {");
            for i in 0..field_count {
                if i > 0 {
                    buf.push_str(", ");
                } else {
                    buf.push(' ');
                }
                let f_name = if fields_ptr.is_null() {
                    ""
                } else {
                    unsafe {
                        let fd = fields_ptr.add(i);
                        raw_str((*fd).name_ptr, (*fd).name_len)
                    }
                };
                buf.push_str(f_name);
                buf.push_str(": ");
                let cur_inst = mutator
                    .get_root(r_inst)
                    .as_ptr_unchecked()
                    .cast::<InstanceObject>();
                let field_val = unsafe {
                    atomic_load_value_relaxed(
                        InstanceObject::slots_ptr(cur_inst).add(generic_count + i),
                    )
                };
                let Some(rendered) = (unsafe { format_value_depth(mutator, field_val, depth + 1) })
                else {
                    mutator.pop_roots_to(mark);
                    return None;
                };
                buf.push_str(&rendered);
            }
            if field_count > 0 {
                buf.push(' ');
            }
            buf.push('}');
            mutator.pop_roots_to(mark);
            Some(buf)
        }
        tag::ARRAY => {
            let mark = mutator.root_mark();
            let r_arr = mutator.push_root(val);
            let mut buf = String::from("[");
            let mut i = 0usize;
            loop {
                let cur_arr = mutator
                    .get_root(r_arr)
                    .as_ptr_unchecked()
                    .cast::<ArrayObject>();
                let cur_len = unsafe { (*cur_arr).len };
                let storage = unsafe { (*cur_arr).storage };
                if i >= cur_len || storage.is_null() {
                    break;
                }
                if i > 0 {
                    buf.push_str(", ");
                }
                let elem = unsafe {
                    atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i))
                };
                let Some(rendered) = (unsafe { format_value_depth(mutator, elem, depth + 1) })
                else {
                    mutator.pop_roots_to(mark);
                    return None;
                };
                buf.push_str(&rendered);
                i += 1;
            }
            buf.push(']');
            mutator.pop_roots_to(mark);
            Some(buf)
        }
        tag::MAP => {
            let mark = mutator.root_mark();
            let r_map = mutator.push_root(val);
            let mut buf = String::from("{");
            let mut first = true;
            let mut i = 0usize;
            loop {
                let cur_map = mutator
                    .get_root(r_map)
                    .as_ptr_unchecked()
                    .cast::<MapObject>();
                let cur_used = unsafe { (*cur_map).used };
                let entries = unsafe { (*cur_map).entries };
                if i >= cur_used || entries.is_null() {
                    break;
                }
                let entry_ptr = unsafe { MapEntriesObject::entries_ptr(entries).add(i) };
                if unsafe { (*entry_ptr).occupied } == 0 {
                    i += 1;
                    continue;
                }
                if !first {
                    buf.push_str(", ");
                }
                first = false;
                let entry_key = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                let Some(k_str) = (unsafe { format_value_depth(mutator, entry_key, depth + 1) })
                else {
                    mutator.pop_roots_to(mark);
                    return None;
                };
                // Reload and re-check bounds after possible GC / mutation in key formatting.
                let cur_map = mutator
                    .get_root(r_map)
                    .as_ptr_unchecked()
                    .cast::<MapObject>();
                let cur_used = unsafe { (*cur_map).used };
                let entries = unsafe { (*cur_map).entries };
                if i >= cur_used || entries.is_null() {
                    break;
                }
                let entry_ptr = unsafe { MapEntriesObject::entries_ptr(entries).add(i) };
                if unsafe { (*entry_ptr).occupied } == 0 {
                    i += 1;
                    continue;
                }
                let entry_val = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                let Some(v_str) = (unsafe { format_value_depth(mutator, entry_val, depth + 1) })
                else {
                    mutator.pop_roots_to(mark);
                    return None;
                };
                buf.push_str(&k_str);
                buf.push_str(": ");
                buf.push_str(&v_str);
                i += 1;
            }
            buf.push('}');
            mutator.pop_roots_to(mark);
            Some(buf)
        }
        tag::TUPLE => {
            let mark = mutator.root_mark();
            let r_tup = mutator.push_root(val);
            let tup = val.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*tup).len };
            let mut buf = String::from("(");
            for i in 0..len {
                if i > 0 {
                    buf.push_str(", ");
                }
                let cur_tup = mutator
                    .get_root(r_tup)
                    .as_ptr_unchecked()
                    .cast::<TupleObject>();
                let elem =
                    unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(cur_tup).add(i)) };
                let Some(rendered) = (unsafe { format_value_depth(mutator, elem, depth + 1) })
                else {
                    mutator.pop_roots_to(mark);
                    return None;
                };
                buf.push_str(&rendered);
            }
            buf.push(')');
            mutator.pop_roots_to(mark);
            Some(buf)
        }
        tag::BYTES => {
            let b = val.as_ptr_unchecked().cast::<BytesObject>();
            Some(format!("<uint8array len={}>", unsafe { (*b).len }))
        }
        tag::CLOSURE
        | tag::BOUND_METHOD
        | tag::RAW_FUNCTION
        | tag::REALIZED_FUNCTION
        | tag::HOST_CLOSURE => Some("<function>".to_string()),
        tag::FUTURE => Some("<future>".to_string()),
        other => Some(format!("<object tag={other}>")),
    }
}

/// Formats an `f64` cleanly.
#[inline]
pub fn format_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".to_string()
    } else if f.is_infinite() {
        if f.is_sign_positive() {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        }
    } else {
        format!("{f}")
    }
}

// ============================================================================
// Array operations
// ============================================================================

/// Returns the length of an `ArrayObject`.
pub unsafe fn array_len(arr: Value) -> i64 {
    if arr.type_id() != tag::ARRAY {
        return 0;
    }
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    #[allow(clippy::cast_possible_wrap)]
    {
        unsafe { (*obj).len as i64 }
    }
}

#[inline]
fn resolve_array_index(len: usize, index: i64) -> Option<usize> {
    if index >= 0 {
        let idx = usize::try_from(index).ok()?;
        if idx < len { Some(idx) } else { None }
    } else {
        #[allow(clippy::cast_possible_wrap)]
        let shifted = (len as i64).checked_add(index)?;
        let idx = usize::try_from(shifted).ok()?;
        if idx < len { Some(idx) } else { None }
    }
}

/// Bounds-checked array read; sets an exception on out-of-bounds.
pub unsafe fn array_get(m: &mut Mutator, arr: Value, index: i64) -> Value {
    if arr.type_id() != tag::ARRAY {
        m.throw_message("IndexOutOfBounds: expected array");
        return Value::NULL;
    }
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let len = unsafe { (*obj).len };
    let storage = unsafe { (*obj).storage };
    let Some(idx) = resolve_array_index(len, index) else {
        m.throw_message(&format!(
            "IndexOutOfBounds: index {index} out of range for length {len}"
        ));
        return Value::NULL;
    };
    if storage.is_null() {
        m.throw_message("IndexOutOfBounds: null array storage");
        return Value::NULL;
    }
    unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(idx)) }
}

/// Bounds-checked array write; sets an exception on out-of-bounds.
pub unsafe fn array_set(m: &mut Mutator, arr: Value, index: i64, val: Value) {
    if arr.type_id() != tag::ARRAY {
        m.throw_message("IndexOutOfBounds: expected array");
        return;
    }
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let len = unsafe { (*obj).len };
    let storage = unsafe { (*obj).storage };
    let Some(idx) = resolve_array_index(len, index) else {
        m.throw_message(&format!(
            "IndexOutOfBounds: index {index} out of range for length {len}"
        ));
        return;
    };
    if storage.is_null() {
        m.throw_message("IndexOutOfBounds: null array storage");
        return;
    }
    unsafe {
        atomic_store_value_pub(ArrayStorageObject::data_ptr(storage).add(idx), val);
    }
}

/// Appends `val` to `arr`, growing backing storage 2x when full (GC-safe).
pub unsafe fn array_push(m: &mut Mutator, arr: Value, val: Value) {
    if arr.type_id() != tag::ARRAY {
        m.throw_message("TypeError: expected array for push");
        return;
    }
    let mark = m.root_mark();
    let r_arr = m.push_root(arr);
    let r_val = m.push_root(val);

    let obj = m.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
    let len = unsafe { (*obj).len };
    let cap = unsafe { (*obj).cap };

    if len >= cap || unsafe { (*obj).storage.is_null() } {
        let new_cap = if cap == 0 { 4 } else { cap.saturating_mul(2) };
        let new_storage = m.alloc_array_storage(new_cap);
        let obj = m.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        unsafe {
            let old_storage = (*obj).storage;
            if !old_storage.is_null() && len > 0 {
                let src = ArrayStorageObject::data_ptr(old_storage);
                let dst = ArrayStorageObject::data_ptr(new_storage);
                for i in 0..len {
                    *dst.add(i) = atomic_load_value_relaxed(src.add(i));
                }
            }
            (*obj).storage = new_storage;
            (*obj).cap = new_cap;
        }
    }

    let obj = m.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
    let v = m.get_root(r_val);
    unsafe {
        atomic_store_value_pub(ArrayStorageObject::data_ptr((*obj).storage).add(len), v);
        (*obj).len = len + 1;
    }

    m.pop_roots_to(mark);
}

/// Pops and returns the last element of `arr`, or `Value::NULL` if empty.
pub unsafe fn array_pop(m: &mut Mutator, arr: Value) -> Value {
    if arr.type_id() != tag::ARRAY {
        m.throw_message("TypeError: expected array for pop");
        return Value::NULL;
    }
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let len = unsafe { (*obj).len };
    let storage = unsafe { (*obj).storage };
    if len == 0 || storage.is_null() {
        return Value::NULL;
    }
    unsafe {
        let new_len = len - 1;
        let data = ArrayStorageObject::data_ptr(storage);
        let val = atomic_load_value_relaxed(data.add(new_len));
        atomic_store_value_pub(data.add(new_len), Value::NULL);
        (*obj).len = new_len;
        val
    }
}

/// Returns a new array containing elements `[start, end)` of `arr`.
pub unsafe fn array_slice(m: &mut Mutator, arr: Value, start: i64, end: i64) -> Value {
    if arr.type_id() != tag::ARRAY {
        return m.alloc_array(0, ptr::null());
    }
    let mark = m.root_mark();
    let r_arr = m.push_root(arr);

    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let len = unsafe { (*obj).len };
    let elem_ty = unsafe { (*obj).elem_ty };

    #[allow(clippy::cast_possible_wrap)]
    let clamp = |idx: i64| -> usize {
        if idx < 0 {
            let shifted = (len as i64).saturating_add(idx);
            usize::try_from(shifted).map_or(0, |v| v.min(len))
        } else {
            usize::try_from(idx).map_or(len, |v| v.min(len))
        }
    };
    let s = clamp(start);
    let e = clamp(end).max(s);
    let slice_len = e - s;

    let out = m.alloc_array(slice_len, elem_ty);
    if slice_len > 0 {
        let src_arr = m.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe {
            let src = ArrayStorageObject::data_ptr((*src_arr).storage).add(s);
            let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
            for i in 0..slice_len {
                *dst.add(i) = atomic_load_value_relaxed(src.add(i));
            }
            (*dst_arr).len = slice_len;
        }
    }

    m.pop_roots_to(mark);
    out
}

/// Joins an array's elements into a `StringObject` separated by `sep`.
pub unsafe fn array_join(m: &mut Mutator, arr: Value, sep: Value) -> Value {
    if arr.type_id() != tag::ARRAY {
        return m.alloc_string("");
    }
    let mark = m.root_mark();
    let r_arr = m.push_root(arr);
    let r_sep = m.push_root(sep);

    let sep_str = unsafe { read_str(m.get_root(r_sep)).unwrap_or("") }.to_string();
    let mut out = String::new();
    let mut i = 0usize;
    loop {
        let cur_arr = m.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        let cur_len = unsafe { (*cur_arr).len };
        let storage = unsafe { (*cur_arr).storage };
        if i >= cur_len || storage.is_null() {
            break;
        }
        if i > 0 {
            out.push_str(&sep_str);
        }
        let elem =
            unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i)) };
        match unsafe { format_value_to_string(m, elem) } {
            Some(part) => out.push_str(&part),
            None => {
                m.pop_roots_to(mark);
                return Value::NULL;
            }
        }
        i += 1;
    }

    m.pop_roots_to(mark);
    m.alloc_string(&out)
}

/// Returns a new array containing the elements of `arr` in reverse order.
pub unsafe fn array_reverse(m: &mut Mutator, arr: Value) -> Value {
    if arr.type_id() != tag::ARRAY {
        return m.alloc_array(0, ptr::null());
    }
    let mark = m.root_mark();
    let r_arr = m.push_root(arr);
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let len = unsafe { (*obj).len };
    let elem_ty = unsafe { (*obj).elem_ty };

    let out = m.alloc_array(len, elem_ty);
    if len > 0 {
        let src_arr = m.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe {
            let src = ArrayStorageObject::data_ptr((*src_arr).storage);
            let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
            for i in 0..len {
                *dst.add(i) = atomic_load_value_relaxed(src.add(len - 1 - i));
            }
            (*dst_arr).len = len;
        }
    }

    m.pop_roots_to(mark);
    out
}

/// Concatenates two arrays into a newly allocated `ArrayObject`.
pub unsafe fn array_concat(m: &mut Mutator, a: Value, b: Value) -> Value {
    let mark = m.root_mark();
    let ra = m.push_root(a);
    let rb = m.push_root(b);

    let (len_a, elem_ty) = if a.type_id() == tag::ARRAY {
        let obj = a.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe { ((*obj).len, (*obj).elem_ty) }
    } else {
        (0, ptr::null())
    };
    let len_b = if b.type_id() == tag::ARRAY {
        unsafe { (*b.as_ptr_unchecked().cast::<ArrayObject>()).len }
    } else {
        0
    };
    let total = len_a.checked_add(len_b).expect("array length overflow");

    let out = m.alloc_array(total, elem_ty);
    if total > 0 {
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe {
            let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
            if len_a > 0 {
                let src_a = m.get_root(ra).as_ptr_unchecked().cast::<ArrayObject>();
                let src = ArrayStorageObject::data_ptr((*src_a).storage);
                for i in 0..len_a {
                    *dst.add(i) = atomic_load_value_relaxed(src.add(i));
                }
            }
            if len_b > 0 {
                let src_b = m.get_root(rb).as_ptr_unchecked().cast::<ArrayObject>();
                let src = ArrayStorageObject::data_ptr((*src_b).storage);
                for i in 0..len_b {
                    *dst.add(len_a + i) = atomic_load_value_relaxed(src.add(i));
                }
            }
            (*dst_arr).len = total;
        }
    }

    m.pop_roots_to(mark);
    out
}

// ============================================================================
// Map operations (open-addressed index + insertion-ordered entries)
// ============================================================================

/// Fast structural key equality for map lookups (non-allocating).
unsafe fn map_key_eq(a: Value, b: Value) -> bool {
    unsafe { map_key_eq_depth(a, b, 0) }
}

unsafe fn map_key_eq_depth(a: Value, b: Value, depth: usize) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        return false;
    }
    let ta = a.type_id();
    let tb = b.type_id();
    if tag::is_string_tag(ta) && tag::is_string_tag(tb) {
        return unsafe { string_eq(a, b) };
    }
    if ta != tb {
        return false;
    }
    match ta {
        tag::NULL | tag::OMITTED => true,
        tag::BOOL => (a.payload.0 != 0) == (b.payload.0 != 0),
        tag::INT => a.payload.0 == b.payload.0,
        tag::FLOAT => {
            let fa = f64::from_bits(a.payload.0 as u64);
            let fb = f64::from_bits(b.payload.0 as u64);
            (fa.is_nan() && fb.is_nan()) || fa == fb
        }
        tag::ENUM_VARIANT => {
            let ea = a.as_ptr_unchecked().cast::<EnumVariantObject>();
            let eb = b.as_ptr_unchecked().cast::<EnumVariantObject>();
            unsafe {
                (*ea).enum_class == (*eb).enum_class && (*ea).discriminant == (*eb).discriminant
            }
        }
        tag::BYTES => {
            let ba = a.as_ptr_unchecked().cast::<BytesObject>();
            let bb = b.as_ptr_unchecked().cast::<BytesObject>();
            let la = unsafe { (*ba).len };
            if la != unsafe { (*bb).len } {
                return false;
            }
            if la == 0 {
                return true;
            }
            unsafe {
                let sa =
                    std::slice::from_raw_parts(BytesStorageObject::data_ptr((*ba).storage), la);
                let sb =
                    std::slice::from_raw_parts(BytesStorageObject::data_ptr((*bb).storage), la);
                sa == sb
            }
        }
        tag::TUPLE => {
            let ta_obj = a.as_ptr_unchecked().cast::<TupleObject>();
            let tb_obj = b.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*ta_obj).len };
            if len != unsafe { (*tb_obj).len } {
                return false;
            }
            for i in 0..len {
                let va =
                    unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(ta_obj).add(i)) };
                let vb =
                    unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(tb_obj).add(i)) };
                if !unsafe { map_key_eq_depth(va, vb, depth + 1) } {
                    return false;
                }
            }
            true
        }
        _ => a.payload.0 == b.payload.0,
    }
}

/// Probes `map` for `key` with precomputed `hash`.
///
/// Returns `Ok(entry_index)` if found, or `Err(first_insert_bucket_idx)` if absent.
unsafe fn map_probe(map: *mut MapObject, key: Value, hash: u64) -> Result<usize, usize> {
    let index = unsafe { (*map).index };
    let entries_obj = unsafe { (*map).entries };
    debug_assert!(!index.is_null() && !entries_obj.is_null());

    let bucket_count = unsafe { (*index).bucket_count };
    debug_assert!(bucket_count >= 2 && bucket_count.is_power_of_two());
    let mask = bucket_count - 1;
    let buckets = unsafe { MapIndexObject::buckets_ptr(index) };
    let entries = unsafe { MapEntriesObject::entries_ptr(entries_obj) };

    #[allow(clippy::cast_possible_truncation)]
    let mut bucket = (hash as usize) & mask;
    let mut first_tombstone: Option<usize> = None;

    loop {
        let slot = unsafe { *buckets.add(bucket) };
        if slot == MAP_BUCKET_EMPTY {
            return Err(first_tombstone.unwrap_or(bucket));
        }
        if slot == MAP_BUCKET_TOMBSTONE {
            if first_tombstone.is_none() {
                first_tombstone = Some(bucket);
            }
        } else {
            #[allow(clippy::cast_sign_loss)]
            let entry_idx = slot as usize;
            let entry = unsafe { entries.add(entry_idx) };
            if unsafe {
                (*entry).occupied != 0
                    && (*entry).hash == hash
                    && map_key_eq(atomic_load_value_relaxed(&raw const (*entry).key), key)
            } {
                return Ok(entry_idx);
            }
        }
        bucket = (bucket + 1) & mask;
    }
}

/// Rehashes `map` to `new_cap` entries (compacting tombstones while preserving
/// insertion order and reusing cached hashes).
unsafe fn map_rehash(mutator: &mut Mutator, r_map: usize, new_cap: usize) {
    let new_cap = new_cap.next_power_of_two().max(4);
    let bucket_count = (new_cap * 2).next_power_of_two();

    let new_entries = mutator.alloc_map_entries(new_cap);
    let mut entries_word = new_entries as usize;
    unsafe { mutator.push_external_word_root(&raw mut entries_word) };

    let new_index = mutator.alloc_map_index(bucket_count);
    mutator.pop_external_root();
    let new_entries = entries_word as *mut MapEntriesObject;

    let map = mutator
        .get_root(r_map)
        .as_ptr_unchecked()
        .cast::<MapObject>();
    unsafe {
        let old_entries = (*map).entries;
        let old_used = (*map).used;
        let dst_entries = MapEntriesObject::entries_ptr(new_entries);
        let dst_buckets = MapIndexObject::buckets_ptr(new_index);
        let mask = (*new_index).bucket_count - 1;

        let mut new_used = 0usize;
        if !old_entries.is_null() {
            let src_entries = MapEntriesObject::entries_ptr(old_entries);
            for i in 0..old_used {
                let src_entry = src_entries.add(i);
                if (*src_entry).occupied == 0 {
                    continue;
                }
                let hash = (*src_entry).hash;
                let key = atomic_load_value_relaxed(&raw const (*src_entry).key);
                let val = atomic_load_value_relaxed(&raw const (*src_entry).val);
                let dst_entry = dst_entries.add(new_used);
                (*dst_entry).key = key;
                (*dst_entry).val = val;
                (*dst_entry).occupied = 1;
                (*dst_entry).hash = hash;
                #[allow(clippy::cast_possible_truncation)]
                let mut b = (hash as usize) & mask;
                while *dst_buckets.add(b) != MAP_BUCKET_EMPTY {
                    b = (b + 1) & mask;
                }
                *dst_buckets.add(b) =
                    i32::try_from(new_used).expect("map entry count exceeds i32::MAX");
                new_used += 1;
            }
        }

        (*map).entries = new_entries;
        (*map).index = new_index;
        (*map).cap = new_cap;
        (*map).used = new_used;
        (*map).len = new_used;
    }
}

/// Returns the number of live entries in a `MapObject`.
pub unsafe fn map_len(map: Value) -> i64 {
    if map.type_id() != tag::MAP {
        return 0;
    }
    #[allow(clippy::cast_possible_wrap)]
    {
        unsafe { (*map.as_ptr_unchecked().cast::<MapObject>()).len as i64 }
    }
}

/// Returns `true` if `map` contains `key`.
pub unsafe fn map_has(m: &Mutator, map: Value, key: Value) -> bool {
    if map.type_id() != tag::MAP {
        return false;
    }
    let obj = map.as_ptr_unchecked().cast::<MapObject>();
    if unsafe { (*obj).len == 0 || (*obj).index.is_null() } {
        return false;
    }
    let Ok(hash) = (unsafe { hash_value(m, key) }) else {
        return false;
    };
    unsafe { map_probe(obj, key, hash).is_ok() }
}

/// Looks up `key` in `map`, returning `Value::NULL` if absent (does not throw).
pub unsafe fn map_get_or_null(m: &Mutator, map: Value, key: Value) -> Value {
    if map.type_id() != tag::MAP {
        return Value::NULL;
    }
    let obj = map.as_ptr_unchecked().cast::<MapObject>();
    if unsafe { (*obj).len == 0 || (*obj).index.is_null() } {
        return Value::NULL;
    }
    let Ok(hash) = (unsafe { hash_value(m, key) }) else {
        return Value::NULL;
    };
    match unsafe { map_probe(obj, key, hash) } {
        Ok(idx) => unsafe {
            atomic_load_value_relaxed(
                &raw const (*MapEntriesObject::entries_ptr((*obj).entries).add(idx)).val,
            )
        },
        Err(_) => Value::NULL,
    }
}

/// Looks up `key` in `map`; throws an exception if `key` is not present or unhashable.
pub unsafe fn map_get(m: &mut Mutator, map: Value, key: Value) -> Value {
    if map.type_id() != tag::MAP {
        m.throw_message("TypeError: expected map");
        return Value::NULL;
    }
    let hash = match unsafe { hash_value(m, key) } {
        Ok(h) => h,
        Err(err) => {
            m.throw_message(&err);
            return Value::NULL;
        }
    };
    let obj = map.as_ptr_unchecked().cast::<MapObject>();
    if unsafe { (*obj).len > 0 && !(*obj).index.is_null() } {
        if let Ok(idx) = unsafe { map_probe(obj, key, hash) } {
            return unsafe {
                atomic_load_value_relaxed(
                    &raw const (*MapEntriesObject::entries_ptr((*obj).entries).add(idx)).val,
                )
            };
        }
    }
    let k_str = unsafe { format_value_to_string(m, key) }.unwrap_or_else(|| "<key>".to_string());
    m.throw_message(&format!("MapKeyNotFound: key `{k_str}` not found"));
    Value::NULL
}

/// Inserts or updates `(key, val)` in `map` while preserving insertion order (GC-safe).
pub unsafe fn map_set(m: &mut Mutator, map: Value, key: Value, val: Value) {
    if map.type_id() != tag::MAP {
        m.throw_message("TypeError: expected map for set");
        return;
    }
    let mark = m.root_mark();
    let r_map = m.push_root(map);
    let r_key = m.push_root(key);
    let r_val = m.push_root(val);

    let hash = match unsafe { hash_value(m, m.get_root(r_key)) } {
        Ok(h) => h,
        Err(err) => {
            m.pop_roots_to(mark);
            m.throw_message(&err);
            return;
        }
    };

    let obj = m.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
    let needs_init =
        unsafe { (*obj).cap == 0 || (*obj).entries.is_null() || (*obj).index.is_null() };
    if needs_init {
        unsafe { map_rehash(m, r_map, 4) };
    }

    let obj = m.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
    let cur_key = m.get_root(r_key);
    if let Ok(existing_idx) = unsafe { map_probe(obj, cur_key, hash) } {
        let v = m.get_root(r_val);
        unsafe {
            atomic_store_value_pub(
                &raw mut (*MapEntriesObject::entries_ptr((*obj).entries).add(existing_idx)).val,
                v,
            );
        }
        m.pop_roots_to(mark);
        return;
    }

    let used = unsafe { (*obj).used };
    let cap = unsafe { (*obj).cap };
    let bucket_count = unsafe { (*(*obj).index).bucket_count };
    if used >= cap || (used + 1) * 10 > bucket_count * 7 {
        let live = unsafe { (*obj).len };
        let next_cap = if live * 2 >= cap {
            cap.saturating_mul(2).max(4)
        } else {
            cap.max(4)
        };
        if next_cap > (i32::MAX as usize) {
            m.pop_roots_to(mark);
            m.throw_message("MapCapacityExceeded: map exceeds maximum entry count");
            return;
        }
        unsafe { map_rehash(m, r_map, next_cap) };
    }

    let obj = m.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
    let cur_key = m.get_root(r_key);
    let cur_val = m.get_root(r_val);
    let bucket = match unsafe { map_probe(obj, cur_key, hash) } {
        Ok(existing) => {
            unsafe {
                atomic_store_value_pub(
                    &raw mut (*MapEntriesObject::entries_ptr((*obj).entries).add(existing)).val,
                    cur_val,
                );
            }
            m.pop_roots_to(mark);
            return;
        }
        Err(b) => b,
    };

    let entry_idx = unsafe { (*obj).used };
    let Ok(entry_i32) = i32::try_from(entry_idx) else {
        m.pop_roots_to(mark);
        m.throw_message("MapCapacityExceeded: map entry index exceeds i32::MAX");
        return;
    };

    unsafe {
        let entry = MapEntriesObject::entries_ptr((*obj).entries).add(entry_idx);
        atomic_store_value_pub(&raw mut (*entry).key, cur_key);
        atomic_store_value_pub(&raw mut (*entry).val, cur_val);
        (*entry).hash = hash;
        (*entry).occupied = 1;
        *MapIndexObject::buckets_ptr((*obj).index).add(bucket) = entry_i32;
        (*obj).used = entry_idx + 1;
        (*obj).len += 1;
    }

    m.pop_roots_to(mark);
}

/// Removes `key` from `map`, returning the removed value or `Value::NULL` if absent.
pub unsafe fn map_remove(m: &mut Mutator, map: Value, key: Value) -> Value {
    if map.type_id() != tag::MAP {
        m.throw_message("TypeError: expected map for remove");
        return Value::NULL;
    }
    let obj = map.as_ptr_unchecked().cast::<MapObject>();
    if unsafe { (*obj).len == 0 || (*obj).index.is_null() } {
        return Value::NULL;
    }
    let Ok(hash) = (unsafe { hash_value(m, key) }) else {
        return Value::NULL;
    };
    let index = unsafe { (*obj).index };
    let mask = unsafe { (*index).bucket_count - 1 };
    let buckets = unsafe { MapIndexObject::buckets_ptr(index) };
    let entries = unsafe { MapEntriesObject::entries_ptr((*obj).entries) };

    #[allow(clippy::cast_possible_truncation)]
    let mut bucket = (hash as usize) & mask;
    loop {
        let slot = unsafe { *buckets.add(bucket) };
        if slot == MAP_BUCKET_EMPTY {
            return Value::NULL;
        }
        if slot != MAP_BUCKET_TOMBSTONE {
            #[allow(clippy::cast_sign_loss)]
            let entry_idx = slot as usize;
            let entry = unsafe { entries.add(entry_idx) };
            if unsafe {
                (*entry).occupied != 0
                    && (*entry).hash == hash
                    && map_key_eq(atomic_load_value_relaxed(&raw const (*entry).key), key)
            } {
                let old_val = unsafe { atomic_load_value_relaxed(&raw const (*entry).val) };
                unsafe {
                    (*entry).occupied = 0;
                    atomic_store_value_pub(&raw mut (*entry).key, Value::NULL);
                    atomic_store_value_pub(&raw mut (*entry).val, Value::NULL);
                    *buckets.add(bucket) = MAP_BUCKET_TOMBSTONE;
                    (*obj).len -= 1;
                }
                return old_val;
            }
        }
        bucket = (bucket + 1) & mask;
    }
}

/// Returns an `ArrayObject` containing all live keys in insertion order.
pub unsafe fn map_keys(m: &mut Mutator, map: Value) -> Value {
    if map.type_id() != tag::MAP {
        return m.alloc_array(0, ptr::null());
    }
    let mark = m.root_mark();
    let r_map = m.push_root(map);
    let obj = map.as_ptr_unchecked().cast::<MapObject>();
    let len = unsafe { (*obj).len };
    let key_ty = unsafe { (*obj).key_ty };

    let out = m.alloc_array(len, key_ty);
    if len > 0 {
        let cur_map = m.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe {
            let src = MapEntriesObject::entries_ptr((*cur_map).entries);
            let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
            let mut written = 0usize;
            for i in 0..(*cur_map).used {
                let entry_ptr = src.add(i);
                if (*entry_ptr).occupied != 0 {
                    *dst.add(written) = atomic_load_value_relaxed(&raw const (*entry_ptr).key);
                    written += 1;
                }
            }
            (*dst_arr).len = written;
        }
    }

    m.pop_roots_to(mark);
    out
}

/// Returns an `ArrayObject` containing all live values in insertion order.
pub unsafe fn map_values(m: &mut Mutator, map: Value) -> Value {
    if map.type_id() != tag::MAP {
        return m.alloc_array(0, ptr::null());
    }
    let mark = m.root_mark();
    let r_map = m.push_root(map);
    let obj = map.as_ptr_unchecked().cast::<MapObject>();
    let len = unsafe { (*obj).len };
    let val_ty = unsafe { (*obj).val_ty };

    let out = m.alloc_array(len, val_ty);
    if len > 0 {
        let cur_map = m.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe {
            let src = MapEntriesObject::entries_ptr((*cur_map).entries);
            let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
            let mut written = 0usize;
            for i in 0..(*cur_map).used {
                let entry_ptr = src.add(i);
                if (*entry_ptr).occupied != 0 {
                    *dst.add(written) = atomic_load_value_relaxed(&raw const (*entry_ptr).val);
                    written += 1;
                }
            }
            (*dst_arr).len = written;
        }
    }

    m.pop_roots_to(mark);
    out
}

// ============================================================================
// Structural Equality & Runtime Type Tests
// ============================================================================

/// Structural equality between any two BAML [`Value`]s, dispatching to
/// `ClassObject::eq_fn` when defined and guarded against cycles.
pub unsafe fn value_eq(m: &mut Mutator, lhs: Value, rhs: Value) -> bool {
    unsafe { value_eq_depth(m, lhs, rhs, 0) }
}

unsafe fn value_eq_depth(m: &mut Mutator, lhs: Value, rhs: Value, depth: usize) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        m.throw_message("RecursionError: maximum recursion depth exceeded in structural equality");
        return false;
    }
    let tl = lhs.type_id();
    let tr = rhs.type_id();

    if tag::is_string_tag(tl) && tag::is_string_tag(tr) {
        return unsafe { string_eq(lhs, rhs) };
    }
    if tl != tr {
        return false;
    }

    match tl {
        tag::NULL | tag::OMITTED => true,
        tag::BOOL => (lhs.payload.0 != 0) == (rhs.payload.0 != 0),
        tag::INT => lhs.payload.0 == rhs.payload.0,
        tag::FLOAT => {
            let a = f64::from_bits(lhs.payload.0 as u64);
            let b = f64::from_bits(rhs.payload.0 as u64);
            a == b
        }
        tag::ENUM_VARIANT => {
            let a = lhs.as_ptr_unchecked().cast::<EnumVariantObject>();
            let b = rhs.as_ptr_unchecked().cast::<EnumVariantObject>();
            unsafe { (*a).enum_class == (*b).enum_class && (*a).discriminant == (*b).discriminant }
        }
        tag::INSTANCE => {
            if lhs.payload.0 == rhs.payload.0 {
                let inst = lhs.as_ptr_unchecked().cast::<InstanceObject>();
                let class = unsafe { (*inst).class };
                if unsafe { (*class).eq_fn.is_none() } {
                    return true;
                }
            }
            let mark = m.root_mark();
            let rl = m.push_root(lhs);
            let rr = m.push_root(rhs);

            let la = lhs.as_ptr_unchecked().cast::<InstanceObject>();
            let rb_ptr = rhs.as_ptr_unchecked().cast::<InstanceObject>();
            let ca = unsafe { (*la).class };
            let cb = unsafe { (*rb_ptr).class };
            if ca != cb {
                m.pop_roots_to(mark);
                return false;
            }
            if let Some(eq_fn) = unsafe { (*ca).eq_fn } {
                let mut out = Value::NULL;
                let (lh, lp) = m.get_root(rl).to_parts();
                let (rh, rp) = m.get_root(rr).to_parts();
                let m_ptr = ptr::from_mut(m).cast::<c_void>();
                unsafe { eq_fn(m_ptr, lh, lp, rh, rp, &raw mut out) };
                m.pop_roots_to(mark);
                return out.as_bool().unwrap_or(false);
            }
            let generic_count = unsafe { (*ca).generic_count as usize };
            let field_count = unsafe { (*ca).field_count as usize };
            for i in 0..field_count {
                let cur_l = m.get_root(rl).as_ptr_unchecked().cast::<InstanceObject>();
                let cur_r = m.get_root(rr).as_ptr_unchecked().cast::<InstanceObject>();
                let vl = unsafe {
                    atomic_load_value_relaxed(
                        InstanceObject::slots_ptr(cur_l).add(generic_count + i),
                    )
                };
                let vr = unsafe {
                    atomic_load_value_relaxed(
                        InstanceObject::slots_ptr(cur_r).add(generic_count + i),
                    )
                };
                if !unsafe { value_eq_depth(m, vl, vr, depth + 1) } {
                    m.pop_roots_to(mark);
                    return false;
                }
            }
            m.pop_roots_to(mark);
            true
        }
        tag::ARRAY => {
            if lhs.payload.0 == rhs.payload.0 {
                return true;
            }
            let mark = m.root_mark();
            let rl = m.push_root(lhs);
            let rr = m.push_root(rhs);
            let mut i = 0usize;
            loop {
                let cur_l = m.get_root(rl).as_ptr_unchecked().cast::<ArrayObject>();
                let cur_r = m.get_root(rr).as_ptr_unchecked().cast::<ArrayObject>();
                let len_l = unsafe { (*cur_l).len };
                let len_r = unsafe { (*cur_r).len };
                if len_l != len_r {
                    m.pop_roots_to(mark);
                    return false;
                }
                if i >= len_l {
                    break;
                }
                let sl = unsafe { (*cur_l).storage };
                let sr = unsafe { (*cur_r).storage };
                if sl.is_null() || sr.is_null() {
                    m.pop_roots_to(mark);
                    return false;
                }
                let vl =
                    unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(sl).add(i)) };
                let vr =
                    unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(sr).add(i)) };
                if !unsafe { value_eq_depth(m, vl, vr, depth + 1) } {
                    m.pop_roots_to(mark);
                    return false;
                }
                i += 1;
            }
            m.pop_roots_to(mark);
            true
        }
        tag::MAP => {
            if lhs.payload.0 == rhs.payload.0 {
                return true;
            }
            let mark = m.root_mark();
            let rl = m.push_root(lhs);
            let rr = m.push_root(rhs);
            let mut i = 0usize;
            loop {
                let cur_l = m.get_root(rl).as_ptr_unchecked().cast::<MapObject>();
                let cur_r = m.get_root(rr).as_ptr_unchecked().cast::<MapObject>();
                if unsafe { (*cur_l).len != (*cur_r).len } {
                    m.pop_roots_to(mark);
                    return false;
                }
                let used = unsafe { (*cur_l).used };
                let entries = unsafe { (*cur_l).entries };
                if i >= used || entries.is_null() {
                    break;
                }
                let entry_ptr = unsafe { MapEntriesObject::entries_ptr(entries).add(i) };
                if unsafe { (*entry_ptr).occupied } == 0 {
                    i += 1;
                    continue;
                }
                let entry_key = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                let entry_val = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                let cur_r_val = m.get_root(rr);
                if !unsafe { map_has(m, cur_r_val, entry_key) } {
                    m.pop_roots_to(mark);
                    return false;
                }
                let other_val = unsafe { map_get_or_null(m, cur_r_val, entry_key) };
                if !unsafe { value_eq_depth(m, entry_val, other_val, depth + 1) } {
                    m.pop_roots_to(mark);
                    return false;
                }
                i += 1;
            }
            m.pop_roots_to(mark);
            true
        }
        tag::TUPLE => {
            if lhs.payload.0 == rhs.payload.0 {
                return true;
            }
            let mark = m.root_mark();
            let rl = m.push_root(lhs);
            let rr = m.push_root(rhs);
            let lt = lhs.as_ptr_unchecked().cast::<TupleObject>();
            let rt = rhs.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*lt).len };
            if len != unsafe { (*rt).len } {
                m.pop_roots_to(mark);
                return false;
            }
            for i in 0..len {
                let cur_l = m.get_root(rl).as_ptr_unchecked().cast::<TupleObject>();
                let cur_r = m.get_root(rr).as_ptr_unchecked().cast::<TupleObject>();
                let vl = unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(cur_l).add(i)) };
                let vr = unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(cur_r).add(i)) };
                if !unsafe { value_eq_depth(m, vl, vr, depth + 1) } {
                    m.pop_roots_to(mark);
                    return false;
                }
            }
            m.pop_roots_to(mark);
            true
        }
        tag::BYTES => {
            let lb = lhs.as_ptr_unchecked().cast::<BytesObject>();
            let rb = rhs.as_ptr_unchecked().cast::<BytesObject>();
            let len = unsafe { (*lb).len };
            if len != unsafe { (*rb).len } {
                return false;
            }
            if len == 0 {
                return true;
            }
            unsafe {
                let sl =
                    std::slice::from_raw_parts(BytesStorageObject::data_ptr((*lb).storage), len);
                let sr =
                    std::slice::from_raw_parts(BytesStorageObject::data_ptr((*rb).storage), len);
                sl == sr
            }
        }
        _ => lhs.payload.0 == rhs.payload.0,
    }
}

/// Checks whether `val` satisfies `ty` at runtime (BAML `is` operator).
pub unsafe fn is_type(m: &mut Mutator, val: Value, ty: *const TypeObject) -> bool {
    if ty.is_null() {
        return true;
    }
    let kind = unsafe { (*ty).kind };
    match kind {
        TypeKind::Unknown => true,
        TypeKind::Never => false,
        TypeKind::Null => val.is_null(),
        TypeKind::Bool => val.type_id() == tag::BOOL,
        TypeKind::Int => val.type_id() == tag::INT,
        TypeKind::Float => val.type_id() == tag::FLOAT,
        TypeKind::String => val.is_string(),
        TypeKind::Bytes => val.type_id() == tag::BYTES,
        TypeKind::Bigint => val.type_id() == tag::BIGINT,
        TypeKind::Type => val.type_id() == tag::TYPE,
        TypeKind::Function => tag::is_callable_tag(val.type_id()),
        TypeKind::Future => val.type_id() == tag::FUTURE,
        TypeKind::Class => {
            if val.type_id() != tag::INSTANCE {
                return false;
            }
            let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
            unsafe { (*inst).class == (*ty).class }
        }
        TypeKind::Enum => {
            if val.type_id() != tag::ENUM_VARIANT {
                return false;
            }
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            unsafe { (*ev).enum_class == (*ty).class }
        }
        TypeKind::Interface => {
            let iface = unsafe { (*ty).interface };
            if iface.is_null() {
                return false;
            }
            unsafe { resolve_interface_rule(m, val, iface).is_some() }
        }
        TypeKind::Optional => {
            if val.is_null() {
                return true;
            }
            let args_len = unsafe { (*ty).args_len };
            if args_len == 0 || unsafe { (*ty).args_ptr.is_null() } {
                return true;
            }
            let inner = unsafe { *(*ty).args_ptr };
            unsafe { is_type(m, val, inner) }
        }
        TypeKind::Union => {
            let args_len = unsafe { (*ty).args_len };
            let args_ptr = unsafe { (*ty).args_ptr };
            if args_ptr.is_null() {
                return false;
            }
            for i in 0..args_len {
                let member = unsafe { *args_ptr.add(i) };
                if unsafe { is_type(m, val, member) } {
                    return true;
                }
            }
            false
        }
        TypeKind::Array => {
            if val.type_id() != tag::ARRAY {
                return false;
            }
            let args_len = unsafe { (*ty).args_len };
            if args_len == 0 || unsafe { (*ty).args_ptr.is_null() } {
                return true;
            }
            let elem_ty = unsafe { *(*ty).args_ptr };
            let arr = val.as_ptr_unchecked().cast::<ArrayObject>();
            let len = unsafe { (*arr).len };
            let storage = unsafe { (*arr).storage };
            if len > 0 && storage.is_null() {
                return false;
            }
            for i in 0..len {
                let elem = unsafe {
                    atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i))
                };
                if !unsafe { is_type(m, elem, elem_ty) } {
                    return false;
                }
            }
            true
        }
        TypeKind::Map => {
            if val.type_id() != tag::MAP {
                return false;
            }
            let args_len = unsafe { (*ty).args_len };
            if args_len < 2 || unsafe { (*ty).args_ptr.is_null() } {
                return true;
            }
            let key_ty = unsafe { *(*ty).args_ptr };
            let val_ty = unsafe { *(*ty).args_ptr.add(1) };
            let map = val.as_ptr_unchecked().cast::<MapObject>();
            let used = unsafe { (*map).used };
            if used == 0 || unsafe { (*map).entries.is_null() } {
                return true;
            }
            let entries = unsafe { MapEntriesObject::entries_ptr((*map).entries) };
            for i in 0..used {
                let entry_ptr = unsafe { entries.add(i) };
                if unsafe { (*entry_ptr).occupied } == 0 {
                    continue;
                }
                let entry_key = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                let entry_val = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                if !unsafe { is_type(m, entry_key, key_ty) }
                    || !unsafe { is_type(m, entry_val, val_ty) }
                {
                    return false;
                }
            }
            true
        }
        TypeKind::Tuple => {
            if val.type_id() != tag::TUPLE {
                return false;
            }
            let tup = val.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*tup).len };
            let args_len = unsafe { (*ty).args_len };
            if len != args_len {
                return false;
            }
            let args_ptr = unsafe { (*ty).args_ptr };
            if args_len > 0 && args_ptr.is_null() {
                return false;
            }
            let slots = unsafe { TupleObject::slots_ptr(tup) };
            for i in 0..len {
                let elem_ty = unsafe { *args_ptr.add(i) };
                let elem = unsafe { atomic_load_value_relaxed(slots.add(i)) };
                if !unsafe { is_type(m, elem, elem_ty) } {
                    return false;
                }
            }
            true
        }
        TypeKind::LiteralInt => {
            val.type_id() == tag::INT && val.payload.0 == unsafe { (*ty).literal_payload }
        }
        TypeKind::LiteralBool => {
            val.type_id() == tag::BOOL
                && (val.payload.0 != 0) == (unsafe { (*ty).literal_payload } != 0)
        }
        TypeKind::LiteralFloat => {
            if val.type_id() != tag::FLOAT {
                return false;
            }
            let a = f64::from_bits(val.payload.0 as u64);
            let b = f64::from_bits(unsafe { (*ty).literal_payload } as u64);
            a == b
        }
        TypeKind::LiteralString => {
            let Some(s) = (unsafe { read_string_bytes(val) }) else {
                return false;
            };
            let lit_ptr = unsafe { (*ty).literal_payload as *const u8 };
            let lit_len = unsafe { (*ty).literal_tag };
            let lit = if lit_len == 0 || lit_ptr.is_null() {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(lit_ptr, lit_len) }
            };
            s == lit
        }
    }
}

// ============================================================================
// Open-World Virtual Dispatch
// ============================================================================

/// Finds the first [`ImplRuleDesc`] in `iface` matching `val`.
pub unsafe fn resolve_interface_rule(
    m: &mut Mutator,
    val: Value,
    iface: *const InterfaceObject,
) -> Option<*const ImplRuleDesc> {
    if iface.is_null() {
        return None;
    }
    let count = unsafe { (*iface).rule_count };
    let rules = unsafe { (*iface).rules_ptr };
    if count == 0 || rules.is_null() {
        return None;
    }

    let val_class = match val.type_id() {
        tag::INSTANCE => unsafe { (*val.as_ptr_unchecked().cast::<InstanceObject>()).class },
        tag::ENUM_VARIANT => unsafe {
            (*val.as_ptr_unchecked().cast::<EnumVariantObject>()).enum_class
        },
        _ => ptr::null(),
    };

    for i in 0..count {
        let rule = unsafe { rules.add(i) };
        let for_class = unsafe { (*rule).for_class };
        if !for_class.is_null() && !val_class.is_null() && for_class == val_class {
            return Some(rule);
        }
        let for_ty = unsafe { (*rule).for_ty };
        if !for_ty.is_null() && unsafe { is_type(m, val, for_ty) } {
            return Some(rule);
        }
    }
    None
}

/// Dispatches an interface method call on `receiver` via `iface`'s implementation rules,
/// rooting every non-`OMITTED` entry in the argument buffer in place across GC.
pub unsafe fn virtual_call(
    m: &mut Mutator,
    receiver: Value,
    iface: *const InterfaceObject,
    method_idx: u32,
    args: &[Value],
) -> Value {
    let idx = method_idx as usize;

    let fn_ptr = if let Some(rule) = unsafe { resolve_interface_rule(m, receiver, iface) } {
        let m_count = unsafe { (*rule).method_count };
        let m_ptr = unsafe { (*rule).methods_ptr };
        let rule_fn = if idx < m_count && !m_ptr.is_null() {
            unsafe { *m_ptr.add(idx) }
        } else {
            ptr::null()
        };
        if !rule_fn.is_null() {
            rule_fn
        } else {
            let def_ptr = unsafe { (*iface).default_methods_ptr };
            let def_count = unsafe { (*iface).method_count as usize };
            if idx < def_count && !def_ptr.is_null() {
                unsafe { *def_ptr.add(idx) }
            } else {
                ptr::null()
            }
        }
    } else {
        ptr::null()
    };

    if fn_ptr.is_null() {
        let iface_name = if iface.is_null() {
            "<null>"
        } else {
            unsafe { raw_str((*iface).name_ptr, (*iface).name_len) }
        };
        m.throw_message(&format!(
            "VirtualCallError: no implementation of `{iface_name}` method #{method_idx}"
        ));
        return Value::NULL;
    }

    let mut full_args = Vec::with_capacity(args.len() + 1);
    full_args.push(receiver);
    full_args.extend_from_slice(args);

    // Register every non-OMITTED element's address as an external Value root so
    // any Cheney GC inside `trampoline` updates `full_args` in place!
    let ext_mark = m.external_root_mark();
    let args_len = full_args.len();
    let base = full_args.as_mut_ptr();
    for i in 0..args_len {
        let slot_ptr = unsafe { base.add(i) };
        if unsafe { !(*slot_ptr).is_omitted() } {
            unsafe { m.push_external_value_root(slot_ptr) };
        }
    }

    let args_ptr = base.cast_const();
    let mut out = Value::NULL;
    let trampoline: TrampolineFn = unsafe { std::mem::transmute(fn_ptr) };
    let m_ptr = ptr::from_mut(m).cast::<c_void>();
    unsafe { trampoline(m_ptr, args_ptr, args_len, &raw mut out) };

    m.pop_external_roots_to(ext_mark);
    drop(full_args);
    out
}

/// Reads an interface field from `receiver` via `iface`'s rule `field_offsets_ptr`.
pub unsafe fn virtual_field_get(
    m: &mut Mutator,
    receiver: Value,
    iface: *const InterfaceObject,
    field_idx: u32,
) -> Value {
    if receiver.type_id() != tag::INSTANCE {
        m.throw_message("VirtualFieldError: receiver is not a class instance");
        return Value::NULL;
    }
    let Some(rule) = (unsafe { resolve_interface_rule(m, receiver, iface) }) else {
        m.throw_message("VirtualFieldError: receiver does not implement interface");
        return Value::NULL;
    };
    let f_count = unsafe { (*rule).field_count };
    let f_ptr = unsafe { (*rule).field_offsets_ptr };
    if (field_idx as usize) >= f_count || f_ptr.is_null() {
        m.throw_message("VirtualFieldError: field index out of range");
        return Value::NULL;
    }
    let slot_idx = unsafe { *f_ptr.add(field_idx as usize) as usize };
    let inst = receiver.as_ptr_unchecked().cast::<InstanceObject>();
    let slot_count = unsafe { (*(*inst).class).slot_count() };
    if slot_idx >= slot_count {
        m.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
        return Value::NULL;
    }
    unsafe { atomic_load_value_relaxed(InstanceObject::slots_ptr(inst).add(slot_idx)) }
}

/// Writes an interface field on `receiver` via `iface`'s rule `field_offsets_ptr`.
pub unsafe fn virtual_field_set(
    m: &mut Mutator,
    receiver: Value,
    iface: *const InterfaceObject,
    field_idx: u32,
    val: Value,
) {
    if receiver.type_id() != tag::INSTANCE {
        m.throw_message("VirtualFieldError: receiver is not a class instance");
        return;
    }
    let Some(rule) = (unsafe { resolve_interface_rule(m, receiver, iface) }) else {
        m.throw_message("VirtualFieldError: receiver does not implement interface");
        return;
    };
    let f_count = unsafe { (*rule).field_count };
    let f_ptr = unsafe { (*rule).field_offsets_ptr };
    if (field_idx as usize) >= f_count || f_ptr.is_null() {
        m.throw_message("VirtualFieldError: field index out of range");
        return;
    }
    let slot_idx = unsafe { *f_ptr.add(field_idx as usize) as usize };
    let inst = receiver.as_ptr_unchecked().cast::<InstanceObject>();
    let slot_count = unsafe { (*(*inst).class).slot_count() };
    if slot_idx >= slot_count {
        m.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
        return;
    }
    unsafe {
        atomic_store_value_pub(InstanceObject::slots_ptr(inst).add(slot_idx), val);
    }
}

// ============================================================================
// Cross-Platform C-ABI Exports (scalar `(hdr, pay)` inputs + `out: *mut Value`)
// ============================================================================

/// Concatenates two BAML strings into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_concat(
    mutator: *mut Mutator,
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        string_concat(
            &mut *mutator,
            Value::from_parts(a_hdr, a_pay),
            Value::from_parts(b_hdr, b_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns the UTF-8 character count of a BAML string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_len(val_hdr: usize, val_pay: usize) -> i64 {
    unsafe { string_len(Value::from_parts(val_hdr, val_pay)) }
}

/// Returns the UTF-8 byte length of a BAML string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_byte_len(val_hdr: usize, val_pay: usize) -> i64 {
    unsafe { string_byte_len(Value::from_parts(val_hdr, val_pay)) }
}

/// Slices a BAML string by UTF-8 character indices `[start, end)` into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_slice(
    mutator: *mut Mutator,
    val_hdr: usize,
    val_pay: usize,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let val = unsafe {
        string_slice(
            &mut *mutator,
            Value::from_parts(val_hdr, val_pay),
            start,
            end,
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Compares two BAML strings for UTF-8 byte equality.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_eq(
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
) -> bool {
    unsafe {
        string_eq(
            Value::from_parts(a_hdr, a_pay),
            Value::from_parts(b_hdr, b_pay),
        )
    }
}

/// Converts any BAML [`Value`] into a newly allocated `StringObject` in `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_to_string(
    mutator: *mut Mutator,
    val_hdr: usize,
    val_pay: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator };
    let res = match unsafe { format_value_to_string(m, Value::from_parts(val_hdr, val_pay)) } {
        Some(s) => m.alloc_string(&s),
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Returns the length of an `ArrayObject`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_len(arr_hdr: usize, arr_pay: usize) -> i64 {
    unsafe { array_len(Value::from_parts(arr_hdr, arr_pay)) }
}

/// Bounds-checked array read into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_get(
    mutator: *mut Mutator,
    arr_hdr: usize,
    arr_pay: usize,
    index: i64,
    out: *mut Value,
) {
    let val = unsafe { array_get(&mut *mutator, Value::from_parts(arr_hdr, arr_pay), index) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Bounds-checked array write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_set(
    mutator: *mut Mutator,
    arr_hdr: usize,
    arr_pay: usize,
    index: i64,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        array_set(
            &mut *mutator,
            Value::from_parts(arr_hdr, arr_pay),
            index,
            Value::from_parts(val_hdr, val_pay),
        );
    }
}

/// Appends a value to an array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_push(
    mutator: *mut Mutator,
    arr_hdr: usize,
    arr_pay: usize,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        array_push(
            &mut *mutator,
            Value::from_parts(arr_hdr, arr_pay),
            Value::from_parts(val_hdr, val_pay),
        );
    }
}

/// Pops the last element of an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_pop(
    mutator: *mut Mutator,
    arr_hdr: usize,
    arr_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { array_pop(&mut *mutator, Value::from_parts(arr_hdr, arr_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Slices an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_slice(
    mutator: *mut Mutator,
    arr_hdr: usize,
    arr_pay: usize,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let val = unsafe {
        array_slice(
            &mut *mutator,
            Value::from_parts(arr_hdr, arr_pay),
            start,
            end,
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Joins an array's elements into a `StringObject` in `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_join(
    mutator: *mut Mutator,
    arr_hdr: usize,
    arr_pay: usize,
    sep_hdr: usize,
    sep_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        array_join(
            &mut *mutator,
            Value::from_parts(arr_hdr, arr_pay),
            Value::from_parts(sep_hdr, sep_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Reverses an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_reverse(
    mutator: *mut Mutator,
    arr_hdr: usize,
    arr_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { array_reverse(&mut *mutator, Value::from_parts(arr_hdr, arr_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Concatenates two arrays into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_concat(
    mutator: *mut Mutator,
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        array_concat(
            &mut *mutator,
            Value::from_parts(a_hdr, a_pay),
            Value::from_parts(b_hdr, b_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns the number of live entries in a `MapObject`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_len(map_hdr: usize, map_pay: usize) -> i64 {
    unsafe { map_len(Value::from_parts(map_hdr, map_pay)) }
}

/// Returns `true` if `map` contains `key`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_has(
    mutator: *const Mutator,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
) -> bool {
    unsafe {
        map_has(
            &*mutator,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
        )
    }
}

/// Looks up `key` in `map` into `out` without throwing if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_or_null(
    mutator: *const Mutator,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        map_get_or_null(
            &*mutator,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Looks up `key` in `map` into `out`, throwing if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get(
    mutator: *mut Mutator,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        map_get(
            &mut *mutator,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Inserts or updates `(key, val)` in `map`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_set(
    mutator: *mut Mutator,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        map_set(
            &mut *mutator,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
            Value::from_parts(val_hdr, val_pay),
        );
    }
}

/// Removes `key` from `map`, writing the removed value (or `null`) to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_remove(
    mutator: *mut Mutator,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        map_remove(
            &mut *mutator,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Writes an `ArrayObject` of live map keys in insertion order to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_keys(
    mutator: *mut Mutator,
    map_hdr: usize,
    map_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { map_keys(&mut *mutator, Value::from_parts(map_hdr, map_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Writes an `ArrayObject` of live map values in insertion order to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_values(
    mutator: *mut Mutator,
    map_hdr: usize,
    map_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { map_values(&mut *mutator, Value::from_parts(map_hdr, map_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Structural equality between two BAML values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_eq(
    mutator: *mut Mutator,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
) -> bool {
    unsafe {
        value_eq(
            &mut *mutator,
            Value::from_parts(lhs_hdr, lhs_pay),
            Value::from_parts(rhs_hdr, rhs_pay),
        )
    }
}

/// Runtime type test (`x is T`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_is_type(
    mutator: *mut Mutator,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
) -> bool {
    unsafe { is_type(&mut *mutator, Value::from_parts(val_hdr, val_pay), ty) }
}

/// Dispatches an interface method call on `receiver`, writing the result to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_call(
    mutator: *mut Mutator,
    recv_hdr: usize,
    recv_pay: usize,
    iface: *const InterfaceObject,
    method_idx: u32,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) {
    let extra = if argc == 0 || args.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args, argc) }
    };
    let res = unsafe {
        virtual_call(
            &mut *mutator,
            Value::from_parts(recv_hdr, recv_pay),
            iface,
            method_idx,
            extra,
        )
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Reads an interface field from `receiver` into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_field_get(
    mutator: *mut Mutator,
    recv_hdr: usize,
    recv_pay: usize,
    iface: *const InterfaceObject,
    field_idx: u32,
    out: *mut Value,
) {
    let val = unsafe {
        virtual_field_get(
            &mut *mutator,
            Value::from_parts(recv_hdr, recv_pay),
            iface,
            field_idx,
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Writes an interface field on `receiver`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_field_set(
    mutator: *mut Mutator,
    recv_hdr: usize,
    recv_pay: usize,
    iface: *const InterfaceObject,
    field_idx: u32,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        virtual_field_set(
            &mut *mutator,
            Value::from_parts(recv_hdr, recv_pay),
            iface,
            field_idx,
            Value::from_parts(val_hdr, val_pay),
        );
    }
}

// ============================================================================
// Exceptions & Panic
// ============================================================================

/// Sets the pending exception on `mutator`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_throw(mutator: *mut Mutator, val_hdr: usize, val_pay: usize) {
    unsafe { (*mutator).set_exception(Value::from_parts(val_hdr, val_pay)) };
}

/// Sets the pending exception with explicit context / stack-trace value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_rethrow(
    mutator: *mut Mutator,
    val_hdr: usize,
    val_pay: usize,
    ctx_hdr: usize,
    ctx_pay: usize,
) {
    unsafe {
        (*mutator).set_exception_with_context(
            Value::from_parts(val_hdr, val_pay),
            Value::from_parts(ctx_hdr, ctx_pay),
        );
    }
}

/// Returns `1` if `mutator` has a pending exception, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_check_exception(mutator: *const Mutator) -> u64 {
    unsafe { (*mutator).header.has_exception }
}

/// Clears and returns the pending exception (`1` if present, `0` if none).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_take_exception(
    mutator: *mut Mutator,
    out_value: *mut Value,
    out_context: *mut Value,
) -> u64 {
    if let Some((val, ctx)) = unsafe { (*mutator).take_exception() } {
        if !out_value.is_null() {
            unsafe { *out_value = val };
        }
        if !out_context.is_null() {
            unsafe { *out_context = ctx };
        }
        1
    } else {
        0
    }
}

/// Raises a runtime panic message with formatted context on `mutator`.
///
/// Marks the allocated panic string's `ObjectHeader` with `PANIC_BIT` so
/// compiled `IsTypeTag { tag: typetag::PANIC }` checks treat runtime panics
/// identically to `baml.panics.*` instances.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_panic(mutator: *mut Mutator, msg_ptr: *const u8, msg_len: usize) {
    let m = unsafe { &mut *mutator };
    let msg = unsafe { raw_str(msg_ptr, msg_len) };
    let formatted = format!("panic: {msg}");
    let val = m.alloc_string(&formatted);
    unsafe {
        let obj = val.as_ptr_unchecked().cast::<StringObject>();
        (*obj).header = (*obj).header.with_panic();
    }
    let mark = m.root_mark();
    let r_val = m.push_root(val);
    let (pc, fp, sp) = if m.header.anchor_head.is_null() {
        (0, 0, 0)
    } else {
        unsafe {
            let seg = &*m.header.anchor_head;
            (seg.anchor_pc, seg.anchor_fp, seg.anchor_sp)
        }
    };
    let ctx_str = format!("stack anchor: pc={pc:#x} fp={fp:#x} sp={sp:#x}");
    let ctx = m.alloc_string(&ctx_str);
    let v = m.get_root(r_val);
    m.pop_roots_to(mark);
    m.set_exception_with_context(v, ctx);
}

/// IEEE-754 floating-point remainder (`a % b`), matching Rust/BAML semantics
/// (including `finite % ±Inf == finite` and exact precision for large quotients).
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_fmod(a: f64, b: f64) -> f64 {
    a % b
}

// ============================================================================
// Core I/O & Environment Natives
// ============================================================================

/// Writes a formatted BAML [`Value`] followed by a newline to stdout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_println(mutator: *mut Mutator, val_hdr: usize, val_pay: usize) {
    let m = unsafe { &mut *mutator };
    if let Some(s) = unsafe { format_value_to_string(m, Value::from_parts(val_hdr, val_pay)) } {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.write_all(b"\n");
    }
}

/// Writes a formatted BAML [`Value`] followed by a newline to stderr.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_eprintln(mutator: *mut Mutator, val_hdr: usize, val_pay: usize) {
    let m = unsafe { &mut *mutator };
    if let Some(s) = unsafe { format_value_to_string(m, Value::from_parts(val_hdr, val_pay)) } {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(s.as_bytes());
        let _ = err.write_all(b"\n");
    }
}

/// Writes the process `argv` as a freshly allocated `string[]` (`ArrayObject`) into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_argv(mutator: *mut Mutator, out: *mut Value) {
    let m = unsafe { &mut *mutator };
    let argv_snapshot = m.argv.clone();
    let mark = m.root_mark();
    let arr = m.alloc_array(argv_snapshot.len(), ptr::null());
    let r_arr = m.push_root(arr);

    for arg in &argv_snapshot {
        let s = m.alloc_string(arg);
        let cur_arr = m.get_root(r_arr);
        unsafe { array_push(m, cur_arr, s) };
    }

    let result = m.get_root(r_arr);
    m.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// Reads an environment variable by BAML string key, writing `string` or `null` to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_env_get(
    mutator: *mut Mutator,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator };
    let key = Value::from_parts(key_hdr, key_pay);
    let val = if let Some(name) = unsafe { read_str(key) } {
        match std::env::var(name) {
            Ok(v) => m.alloc_string(&v),
            Err(_) => Value::NULL,
        }
    } else {
        Value::NULL
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Terminates the process immediately with exit status `code`.
#[unsafe(no_mangle)]
#[allow(clippy::exit)]
pub extern "C" fn baml_rt_exit(code: i32) -> ! {
    std::process::exit(code);
}
