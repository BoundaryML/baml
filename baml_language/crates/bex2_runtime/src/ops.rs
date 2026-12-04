//! Core runtime operations and cross-platform C-ABI helpers for Cranelift-compiled BAML code:
//! - Strings (`StringObject`, `StringSliceObject`, non-moving `ExternalStringObject`).
//! - Wait-free `ArrayObject` reads + lock-serialized writes with optimistic pre-allocation.
//! - 27-bit header seqlock `MapObject` reads + lock-serialized writes with optimistic pre-allocation.
//! - Non-moving `Arc<[u8]>` `BytesObject` (`uint8array`).
//! - Structural equality, type tests, open-world virtual dispatch, exceptions, and core I/O.

use std::{
    ffi::c_void,
    io::Write,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicI32, AtomicU8, AtomicU64, AtomicUsize, Ordering, fence},
    },
};

use bex2_heap::{
    EXTERNAL_STRING_THRESHOLD, OSWorker, box_arc_bytes_backing, drop_arc_bytes_backing,
};
use bex2_heap_types::{
    exports::TrampolineFn,
    layout::{MAP_BUCKET_EMPTY, MAP_BUCKET_TOMBSTONE},
    object::{
        ArrayObject, ArrayStorageObject, BytesObject, EnumVariantObject, ExternalStringObject,
        ImplRuleDesc, InstanceObject, InterfaceObject, MapEntriesObject, MapIndexObject, MapObject,
        StringObject, StringSliceObject, TupleObject, TypeKind, TypeObject,
    },
    value::{
        LOCK_BIT, ObjectHeader, Value, atomic_load_u128_relaxed, atomic_load_value_relaxed,
        atomic_store_u128_pub, atomic_store_value_pub, fnv1a_27, tag,
    },
};

/// Maximum structural recursion depth for equality, formatting, and hashing (cycle guard).
pub const MAX_RECURSION_DEPTH: usize = 128;

// ============================================================================
// Safepoint-Aware Container Lock Helpers (ObjectHeader::LOCK_BIT)
// ============================================================================

/// Acquires `LOCK_BIT` on the rooted container at `root_idx` using TTAS backoff,
/// polling safepoints under contention (reloading the possibly GC-relocated root
/// address on each retry).
///
/// INVARIANT: Never allocate, trigger GC, or invoke BAML callbacks while holding `LOCK_BIT`.
#[inline]
unsafe fn lock_container_rooted<T>(worker: &mut OSWorker, root_idx: usize) -> *mut T {
    let mut spins: u32 = 0;
    loop {
        let obj = worker.get_root(root_idx).as_ptr_unchecked().cast::<T>();
        let hdr_atom = unsafe { &*(obj.cast::<AtomicUsize>()) };
        let cur = hdr_atom.load(Ordering::Relaxed);
        if (cur & LOCK_BIT) == 0 {
            if hdr_atom
                .compare_exchange_weak(cur, cur | LOCK_BIT, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                // Order the `LOCK_BIT` store before all subsequent writer mutations
                // on weakly-ordered architectures (e.g. ARM64) so seqlock readers
                // never observe mutated fields while reading `LOCK_BIT == 0`.
                fence(Ordering::Release);
                return obj;
            }
        }
        spins = spins.wrapping_add(1);
        if spins < 16 {
            std::hint::spin_loop();
        } else {
            worker.poll_safepoint();
            std::thread::yield_now();
            spins = 0;
        }
    }
}

/// Releases `LOCK_BIT` on `obj` without modifying bits `0..62`.
#[inline]
unsafe fn unlock_container<T>(obj: *mut T) {
    let hdr_atom = unsafe { &*(obj.cast::<AtomicUsize>()) };
    let cur = hdr_atom.load(Ordering::Relaxed);
    debug_assert_ne!(
        cur & LOCK_BIT,
        0,
        "unlock_container called without LOCK_BIT"
    );
    hdr_atom.store(cur & !LOCK_BIT, Ordering::Release);
}

/// Releases `LOCK_BIT` on a `MapObject` while atomically incrementing its 27-bit
/// seqlock version counter in bits `32..58` (`Release` ordering).
#[inline]
unsafe fn unlock_map_bump_version(map: *mut MapObject) {
    let hdr_atom = unsafe { &*(map.cast::<AtomicUsize>()) };
    let cur = ObjectHeader(hdr_atom.load(Ordering::Relaxed));
    debug_assert!(
        cur.is_locked(),
        "unlock_map_bump_version called without LOCK_BIT"
    );
    let next = cur.next_seqlock_version().without_lock();
    hdr_atom.store(next.0, Ordering::Release);
}

/// Wait-free snapshot of `(len, storage)` from `ArrayObject` using ONE 128-bit
/// relaxed load + Acquire fence (0 locks, 0 atomic writes).
#[inline]
unsafe fn snapshot_array_len_and_storage(
    arr: *const ArrayObject,
) -> (usize, *mut ArrayStorageObject) {
    let (len, storage_addr) =
        unsafe { atomic_load_u128_relaxed((&raw const (*arr).len).cast::<u128>()) };
    fence(Ordering::Acquire);
    (len, storage_addr as *mut ArrayStorageObject)
}

/// Publishes `(len, storage)` to a locked `ArrayObject` in ONE 128-bit
/// publication-safe store.
#[inline]
unsafe fn publish_array_len_and_storage(
    arr: *mut ArrayObject,
    len: usize,
    storage: *mut ArrayStorageObject,
) {
    unsafe {
        atomic_store_u128_pub(
            (&raw mut (*arr).len).cast::<u128>(),
            len as u64,
            storage as u64,
        );
    }
}

/// Reads a `BytesObject`'s byte slice (`&[]` when `len == 0` or `data_ptr` is null).
#[inline]
pub unsafe fn read_bytes_slice<'a>(val: Value) -> Option<&'a [u8]> {
    if val.type_id() != tag::BYTES {
        return None;
    }
    let b = val.as_ptr_unchecked().cast::<BytesObject>();
    let len = unsafe { (*b).len };
    let ptr = unsafe { (*b).data_ptr };
    if len == 0 || ptr.is_null() {
        Some(&[])
    } else {
        Some(unsafe { std::slice::from_raw_parts(ptr, len) })
    }
}

// ============================================================================
// String helpers (`STRING`, `STRING_SLICE`, `EXTERNAL_STRING`)
// ============================================================================

/// Reads a `STRING`, `STRING_SLICE`, or `EXTERNAL_STRING` value's UTF-8 byte slice.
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
        tag::EXTERNAL_STRING => {
            let ptr = val.as_ptr_unchecked().cast::<ExternalStringObject>();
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

/// Reads a `STRING`, `STRING_SLICE`, or `EXTERNAL_STRING` value as `&str`.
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

/// Returns the non-zero 27-bit hash of an [`ExternalStringObject`], atomically
/// caching it into bits `32..58` of `(*obj).header` when `in_heap` is true.
pub unsafe fn external_string_cached_hash(obj: *mut ExternalStringObject, in_heap: bool) -> u32 {
    let hdr_atom = unsafe { &*ptr::addr_of!((*obj).header).cast::<AtomicU64>() };
    let mut cur = hdr_atom.load(Ordering::Relaxed);
    #[allow(clippy::cast_possible_truncation)]
    let cached = ObjectHeader(cur as usize).payload_27();
    if cached != 0 {
        return cached;
    }
    let len = unsafe { (*obj).byte_len };
    let data = unsafe { (*obj).data_ptr };
    let bytes = if len == 0 || data.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data, len) }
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
pub unsafe fn hash_value(worker: &OSWorker, val: Value) -> Result<u64, String> {
    unsafe { hash_value_depth(worker, val, 0) }
}

unsafe fn hash_value_depth(worker: &OSWorker, val: Value, depth: usize) -> Result<u64, String> {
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
            let in_heap = worker.runtime.heap.contains(s as usize);
            Ok(u64::from(unsafe { string_cached_hash(s, in_heap) }))
        }
        tag::EXTERNAL_STRING => {
            let s = val.as_ptr_unchecked().cast::<ExternalStringObject>();
            let in_heap = worker.runtime.heap.contains(s as usize);
            Ok(u64::from(unsafe {
                external_string_cached_hash(s, in_heap)
            }))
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
            let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
            Ok(splitmix64(
                u64::from(fnv1a_27(bytes)) ^ (bytes.len() as u64),
            ))
        }
        tag::TUPLE => {
            let tup = val.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*tup).len };
            let slots = unsafe { TupleObject::slots_ptr(tup) };
            let mut acc: u64 = 0x9e37_79b9_7f4a_7c15 ^ (len as u64);
            for i in 0..len {
                let elem = unsafe { atomic_load_value_relaxed(slots.add(i)) };
                let eh = unsafe { hash_value_depth(worker, elem, depth + 1)? };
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

/// Concatenates two BAML strings into a newly allocated `StringObject` (or
/// `ExternalStringObject` when `total >= 4 KiB`).
pub unsafe fn string_concat(w: &mut OSWorker, a: Value, b: Value) -> Value {
    let mark = w.root_mark();
    let ra = w.push_root(a);
    let rb = w.push_root(b);

    let len_a = unsafe { read_string_bytes(w.get_root(ra)).map_or(0, <[u8]>::len) };
    let len_b = unsafe { read_string_bytes(w.get_root(rb)).map_or(0, <[u8]>::len) };
    let total = len_a.checked_add(len_b).expect("string length overflow");

    if total >= EXTERNAL_STRING_THRESHOLD {
        let mut buf = Vec::with_capacity(total);
        if let Some(sa) = unsafe { read_string_bytes(w.get_root(ra)) } {
            buf.extend_from_slice(sa);
        }
        if let Some(sb) = unsafe { read_string_bytes(w.get_root(rb)) } {
            buf.extend_from_slice(sb);
        }
        let arc: Arc<[u8]> = Arc::from(buf);
        let result = w.alloc_external_string_from_arc(arc);
        w.pop_roots_to(mark);
        return result;
    }

    let raw = w.alloc_raw(StringObject::alloc_size(total));
    let dst_obj = raw.cast::<StringObject>();
    unsafe {
        (*dst_obj).header = ObjectHeader::new(tag::STRING);
        (*dst_obj).byte_len = total;
        let dst = StringObject::data_ptr_mut(dst_obj);
        if let Some(sa) = read_string_bytes(w.get_root(ra)) {
            if !sa.is_empty() {
                ptr::copy_nonoverlapping(sa.as_ptr(), dst, sa.len());
            }
        }
        if let Some(sb) = read_string_bytes(w.get_root(rb)) {
            if !sb.is_empty() {
                ptr::copy_nonoverlapping(sb.as_ptr(), dst.add(len_a), sb.len());
            }
        }
    }

    w.pop_roots_to(mark);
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
pub unsafe fn string_slice(w: &mut OSWorker, val: Value, start: i64, end: i64) -> Value {
    let Some(s) = (unsafe { read_str(val) }) else {
        return w.alloc_string("");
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
            unsafe { w.alloc_string_slice(parent, byte_start, byte_len) }
        }
        tag::STRING_SLICE => {
            let slice = val.as_ptr_unchecked().cast::<StringSliceObject>();
            let root_parent = unsafe { (*slice).parent };
            let root_off = unsafe { (*slice).byte_offset.saturating_add(byte_start) };
            unsafe { w.alloc_string_slice(root_parent, root_off, byte_len) }
        }
        tag::EXTERNAL_STRING => {
            let owned = s[byte_start..byte_end].to_string();
            w.alloc_string(&owned)
        }
        _ => w.alloc_string(""),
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
/// threw an exception on `worker`. Guarded against cyclic object graphs.
pub unsafe fn format_value_to_string(worker: &mut OSWorker, val: Value) -> Option<String> {
    unsafe { format_value_depth(worker, val, 0, false) }
}

/// Formats a [`Value`] structurally, skipping any top-level custom `to_string_fn`
/// hook on `val` itself (while still honoring hooks on nested fields).
pub unsafe fn format_value_to_string_default(worker: &mut OSWorker, val: Value) -> Option<String> {
    unsafe { format_value_depth(worker, val, 0, true) }
}

unsafe fn format_value_depth(
    worker: &mut OSWorker,
    val: Value,
    depth: usize,
    skip_top_hook: bool,
) -> Option<String> {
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
        tag::BIGINT => Some(bigint_to_i128(val).to_string()),
        tag::STRING | tag::STRING_SLICE | tag::EXTERNAL_STRING => {
            Some(unsafe { read_str(val).unwrap_or("") }.to_string())
        }
        tag::ENUM_VARIANT => {
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            let name = unsafe { raw_str((*ev).name_ptr, (*ev).name_len) };
            Some(name.to_string())
        }
        tag::INSTANCE => {
            let mark = worker.root_mark();
            let r_inst = worker.push_root(val);
            let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
            let class = unsafe { (*inst).class };
            if !skip_top_hook && let Some(to_str_fn) = unsafe { (*class).to_string_fn } {
                let mut out = Value::NULL;
                let (ih, ip) = worker.get_root(r_inst).to_parts();
                let w_ptr = ptr::from_mut(worker).cast::<c_void>();
                unsafe { to_str_fn(w_ptr, ih, ip, &raw mut out) };
                worker.pop_roots_to(mark);
                if worker.has_exception() {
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
                let cur_inst = worker
                    .get_root(r_inst)
                    .as_ptr_unchecked()
                    .cast::<InstanceObject>();
                let field_val = unsafe {
                    atomic_load_value_relaxed(
                        InstanceObject::slots_ptr(cur_inst).add(generic_count + i),
                    )
                };
                let Some(rendered) =
                    (unsafe { format_value_depth(worker, field_val, depth + 1, false) })
                else {
                    worker.pop_roots_to(mark);
                    return None;
                };
                buf.push_str(&rendered);
            }
            if field_count > 0 {
                buf.push(' ');
            }
            buf.push('}');
            worker.pop_roots_to(mark);
            Some(buf)
        }
        tag::ARRAY => {
            let mark = worker.root_mark();
            let r_arr = worker.push_root(val);
            let mut buf = String::from("[");
            let mut i = 0usize;
            loop {
                let cur_arr = worker
                    .get_root(r_arr)
                    .as_ptr_unchecked()
                    .cast::<ArrayObject>();
                let (cur_len, storage) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                if i >= cur_len || storage.is_null() {
                    break;
                }
                if i > 0 {
                    buf.push_str(", ");
                }
                let elem = unsafe {
                    atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i))
                };
                let Some(rendered) =
                    (unsafe { format_value_depth(worker, elem, depth + 1, false) })
                else {
                    worker.pop_roots_to(mark);
                    return None;
                };
                buf.push_str(&rendered);
                i += 1;
            }
            buf.push(']');
            worker.pop_roots_to(mark);
            Some(buf)
        }
        tag::MAP => {
            let mark = worker.root_mark();
            let r_map = worker.push_root(val);
            let mut buf = String::from("{");
            let mut first = true;
            let cur_map = worker
                .get_root(r_map)
                .as_ptr_unchecked()
                .cast::<MapObject>();
            let entries_addr = unsafe {
                (&*(&raw const (*cur_map).entries).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            let used = unsafe {
                (&*(&raw const (*cur_map).used).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            if entries_addr != 0 && used > 0 {
                let entries_obj = entries_addr as *mut MapEntriesObject;
                let limit = used.min(unsafe { (*entries_obj).cap });
                let r_entries =
                    worker.push_root(Value::ptr(tag::MAP_ENTRIES, entries_obj.cast::<u8>()));
                for i in 0..limit {
                    let cur_entries = worker
                        .get_root(r_entries)
                        .as_ptr_unchecked()
                        .cast::<MapEntriesObject>();
                    let entry_ptr = unsafe { MapEntriesObject::entries_ptr(cur_entries).add(i) };
                    let occupied = unsafe {
                        (&*(&raw const (*entry_ptr).occupied).cast::<AtomicU64>())
                            .load(Ordering::Acquire)
                    };
                    if occupied == 0 {
                        continue;
                    }
                    let entry_key =
                        unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                    let entry_val =
                        unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                    let r_val = worker.push_root(entry_val);
                    let Some(k_str) =
                        (unsafe { format_value_depth(worker, entry_key, depth + 1, false) })
                    else {
                        worker.pop_roots_to(mark);
                        return None;
                    };
                    let cur_val = worker.get_root(r_val);
                    worker.pop_roots_to(r_val);
                    let Some(v_str) =
                        (unsafe { format_value_depth(worker, cur_val, depth + 1, false) })
                    else {
                        worker.pop_roots_to(mark);
                        return None;
                    };
                    if !first {
                        buf.push_str(", ");
                    }
                    first = false;
                    buf.push_str(&k_str);
                    buf.push_str(": ");
                    buf.push_str(&v_str);
                }
            }
            buf.push('}');
            worker.pop_roots_to(mark);
            Some(buf)
        }
        tag::TUPLE => {
            let mark = worker.root_mark();
            let r_tup = worker.push_root(val);
            let tup = val.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*tup).len };
            let mut buf = String::from("(");
            for i in 0..len {
                if i > 0 {
                    buf.push_str(", ");
                }
                let cur_tup = worker
                    .get_root(r_tup)
                    .as_ptr_unchecked()
                    .cast::<TupleObject>();
                let elem =
                    unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(cur_tup).add(i)) };
                let Some(rendered) =
                    (unsafe { format_value_depth(worker, elem, depth + 1, false) })
                else {
                    worker.pop_roots_to(mark);
                    return None;
                };
                buf.push_str(&rendered);
            }
            buf.push(')');
            worker.pop_roots_to(mark);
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
// Array operations (Wait-Free Reads + Lock-Serialized Writes)
// ============================================================================

/// Wait-free lock-free `Acquire` load of an `ArrayObject` or `BytesObject`'s length.
pub unsafe fn array_len(arr: Value) -> i64 {
    match arr.type_id() {
        tag::ARRAY => {
            let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
            let len = unsafe {
                (&*(&raw const (*obj).len).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            #[allow(clippy::cast_possible_wrap)]
            {
                len as i64
            }
        }
        tag::BYTES => {
            let obj = arr.as_ptr_unchecked().cast::<BytesObject>();
            #[allow(clippy::cast_possible_wrap)]
            {
                unsafe { (*obj).len as i64 }
            }
        }
        _ => 0,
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

/// Wait-free bounds-checked array (or `uint8array`) read:
/// - `ArrayObject`: ONE 128-bit `atomic_load_u128_relaxed` snapshotting `(len, storage)`,
///   bounds check, and ONE `atomic_load_value_relaxed` on `storage.data[idx]`.
/// - `BytesObject`: bounds check (supporting negative indices) and atomic byte read,
///   returning `Value::int(byte)`.
pub unsafe fn array_get(w: &mut OSWorker, arr: Value, index: i64) -> Value {
    if arr.type_id() == tag::BYTES {
        let obj = arr.as_ptr_unchecked().cast::<BytesObject>();
        let len = unsafe { (*obj).len };
        let Some(idx) = resolve_array_index(len, index) else {
            w.throw_message(&format!(
                "IndexOutOfBounds: index {index} out of range for length {len}"
            ));
            return Value::NULL;
        };
        let data_ptr = unsafe { (*obj).data_ptr };
        if data_ptr.is_null() {
            w.throw_message("IndexOutOfBounds: null bytes storage");
            return Value::NULL;
        }
        let byte = unsafe { (&*data_ptr.add(idx).cast::<AtomicU8>()).load(Ordering::Acquire) };
        return Value::int(i64::from(byte));
    }
    if arr.type_id() != tag::ARRAY {
        w.throw_message("IndexOutOfBounds: expected array");
        return Value::NULL;
    }
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(obj) };
    let Some(idx) = resolve_array_index(len, index) else {
        w.throw_message(&format!(
            "IndexOutOfBounds: index {index} out of range for length {len}"
        ));
        return Value::NULL;
    };
    if storage.is_null() {
        w.throw_message("IndexOutOfBounds: null array storage");
        return Value::NULL;
    }
    unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(idx)) }
}

/// Lock-serialized bounds-checked array (or `uint8array`) write (never allocates/throws
/// while holding `LOCK_BIT`). For `uint8array`, masks `val` to the low 8 bits (`& 0xff`).
pub unsafe fn array_set(w: &mut OSWorker, arr: Value, index: i64, val: Value) {
    if arr.type_id() == tag::BYTES {
        if val.type_id() != tag::INT {
            w.throw_message("TypeError: uint8array index assignment requires int");
            return;
        }
        #[allow(clippy::cast_possible_truncation)]
        let byte = (val.payload.0 & 0xff) as u8;
        let mark = w.root_mark();
        let r_arr = w.push_root(arr);

        let obj = unsafe { lock_container_rooted::<BytesObject>(w, r_arr) };
        let len = unsafe { (*obj).len };
        let resolved = resolve_array_index(len, index);
        if let Some(idx) = resolved {
            let data_ptr = unsafe { (*obj).data_ptr };
            let backing = unsafe { (*obj).backing };
            if !data_ptr.is_null() {
                let mut old_backing: *const c_void = ptr::null();
                if !backing.is_null() {
                    let arc_ref = unsafe { &*backing.cast::<Arc<[u8]>>() };
                    if Arc::strong_count(arc_ref) > 1 {
                        let mut owned = arc_ref.to_vec();
                        owned[idx] = byte;
                        let new_arc: Arc<[u8]> = Arc::from(owned.into_boxed_slice());
                        let new_data_ptr = new_arc.as_ptr().cast_mut();
                        let new_backing = box_arc_bytes_backing(new_arc);
                        old_backing = backing;
                        unsafe {
                            (*obj).data_ptr = new_data_ptr;
                            (*obj).backing = new_backing;
                        }
                    } else {
                        unsafe {
                            (&*data_ptr.add(idx).cast::<AtomicU8>()).store(byte, Ordering::Release);
                        }
                    }
                } else {
                    unsafe {
                        (&*data_ptr.add(idx).cast::<AtomicU8>()).store(byte, Ordering::Release);
                    }
                }
                unsafe { unlock_container(obj) };
                if !old_backing.is_null() {
                    unsafe { drop_arc_bytes_backing(old_backing) };
                }
                w.pop_roots_to(mark);
                return;
            }
        }

        // Release LOCK_BIT BEFORE allocating exception string!
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        if resolved.is_none() {
            w.throw_message(&format!(
                "IndexOutOfBounds: index {index} out of range for length {len}"
            ));
        } else {
            w.throw_message("IndexOutOfBounds: null bytes storage");
        }
        return;
    }
    if arr.type_id() != tag::ARRAY {
        w.throw_message("IndexOutOfBounds: expected array");
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_val = w.push_root(val);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    let len = unsafe { (*obj).len };
    let storage = unsafe { (*obj).storage };
    let resolved = resolve_array_index(len, index);
    if let Some(idx) = resolved
        && !storage.is_null()
    {
        let cur_val = w.get_root(r_val);
        unsafe {
            atomic_store_value_pub(ArrayStorageObject::data_ptr(storage).add(idx), cur_val);
            unlock_container(obj);
        }
        w.pop_roots_to(mark);
        return;
    }

    // Release LOCK_BIT BEFORE allocating exception string!
    unsafe { unlock_container(obj) };
    w.pop_roots_to(mark);
    if resolved.is_none() {
        w.throw_message(&format!(
            "IndexOutOfBounds: index {index} out of range for length {len}"
        ));
    } else {
        w.throw_message("IndexOutOfBounds: null array storage");
    }
}

/// Lock-serialized append to `arr` with optimistic pre-allocation on growth:
/// NEVER allocates or triggers GC while holding `LOCK_BIT`, and publishes
/// `(new_len, storage)` atomically via ONE 128-bit `atomic_store_u128_pub`.
pub unsafe fn array_push(w: &mut OSWorker, arr: Value, val: Value) {
    if arr.type_id() != tag::ARRAY {
        w.throw_message("TypeError: expected array for push");
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_val = w.push_root(val);

    loop {
        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        let len = unsafe { (*obj).len };
        let storage = unsafe { (*obj).storage };
        let cap = if storage.is_null() {
            0
        } else {
            unsafe { (*storage).cap }
        };

        // Fast path: fits in existing storage.
        if len < cap && !storage.is_null() {
            let v = w.get_root(r_val);
            unsafe {
                atomic_store_value_pub(ArrayStorageObject::data_ptr(storage).add(len), v);
                publish_array_len_and_storage(obj, len + 1, storage);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        // Growth needed: release LOCK_BIT BEFORE allocating new ArrayStorageObject!
        let desired_cap = if cap == 0 { 4 } else { cap.saturating_mul(2) };
        unsafe { unlock_container(obj) };

        let new_storage = w.alloc_array_storage(desired_cap);
        let r_new_storage = w.push_root(Value::ptr(tag::ARRAY_STORAGE, new_storage.cast::<u8>()));

        // Re-acquire LOCK_BIT on possibly GC-relocated ArrayObject.
        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        let cur_len = unsafe { (*obj).len };
        let cur_storage = unsafe { (*obj).storage };
        let cur_cap = if cur_storage.is_null() {
            0
        } else {
            unsafe { (*cur_storage).cap }
        };

        if cur_len < cur_cap && !cur_storage.is_null() {
            // Another writer already grew the array; push into existing storage directly.
            let v = w.get_root(r_val);
            unsafe {
                atomic_store_value_pub(ArrayStorageObject::data_ptr(cur_storage).add(cur_len), v);
                publish_array_len_and_storage(obj, cur_len + 1, cur_storage);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        if cur_len < desired_cap {
            // Install our pre-allocated storage, copy elements, and publish atomically.
            let prealloc = w
                .get_root(r_new_storage)
                .as_ptr_unchecked()
                .cast::<ArrayStorageObject>();
            let v = w.get_root(r_val);
            unsafe {
                let dst = ArrayStorageObject::data_ptr(prealloc);
                if !cur_storage.is_null() && cur_len > 0 {
                    let src = ArrayStorageObject::data_ptr(cur_storage);
                    for i in 0..cur_len {
                        *dst.add(i) = atomic_load_value_relaxed(src.add(i));
                    }
                }
                *dst.add(cur_len) = v;
                publish_array_len_and_storage(obj, cur_len + 1, prealloc);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        // Another writer grew and filled beyond `desired_cap` while we allocated; retry.
        unsafe { unlock_container(obj) };
        w.pop_roots_to(r_new_storage);
    }
}

/// Lock-serialized pop of the last element of `arr`, or `Value::NULL` if empty.
pub unsafe fn array_pop(w: &mut OSWorker, arr: Value) -> Value {
    if arr.type_id() != tag::ARRAY {
        w.throw_message("TypeError: expected array for pop");
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    let len = unsafe { (*obj).len };
    let storage = unsafe { (*obj).storage };
    if len == 0 || storage.is_null() {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    }

    let val = unsafe {
        let new_len = len - 1;
        let data = ArrayStorageObject::data_ptr(storage);
        let popped = atomic_load_value_relaxed(data.add(new_len));
        // Shrink visible length atomically without overwriting `data[new_len]`:
        // concurrent wait-free `array_get` readers holding an older `(len, storage)`
        // snapshot must continue reading valid values, while Stop-The-World GC
        // clears dead tail slots `storage.data[arr.len..storage.cap]` to `Value::NULL`.
        publish_array_len_and_storage(obj, new_len, storage);
        unlock_container(obj);
        popped
    };
    w.pop_roots_to(mark);
    val
}

/// Returns a new array containing elements `[start, end)` of `arr`.
pub unsafe fn array_slice(w: &mut OSWorker, arr: Value, start: i64, end: i64) -> Value {
    if arr.type_id() != tag::ARRAY {
        return w.alloc_array(0, ptr::null());
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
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

    let out = w.alloc_array(slice_len, elem_ty);
    if slice_len > 0 {
        let src_arr = w.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        let (cur_len, src_storage) = unsafe { snapshot_array_len_and_storage(src_arr) };
        let actual_len = cur_len.saturating_sub(s).min(slice_len);
        if actual_len > 0 && !src_storage.is_null() {
            unsafe {
                let src = ArrayStorageObject::data_ptr(src_storage).add(s);
                let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
                for i in 0..actual_len {
                    *dst.add(i) = atomic_load_value_relaxed(src.add(i));
                }
                publish_array_len_and_storage(dst_arr, actual_len, (*dst_arr).storage);
            }
        }
    }

    w.pop_roots_to(mark);
    out
}

/// Joins an array's elements into a string separated by `sep`.
pub unsafe fn array_join(w: &mut OSWorker, arr: Value, sep: Value) -> Value {
    if arr.type_id() != tag::ARRAY {
        return w.alloc_string("");
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_sep = w.push_root(sep);

    let sep_str = unsafe { read_str(w.get_root(r_sep)).unwrap_or("") }.to_string();
    let mut out = String::new();
    let mut i = 0usize;
    loop {
        let cur_arr = w.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        let (cur_len, storage) = unsafe { snapshot_array_len_and_storage(cur_arr) };
        if i >= cur_len || storage.is_null() {
            break;
        }
        if i > 0 {
            out.push_str(&sep_str);
        }
        let elem =
            unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i)) };
        match unsafe { format_value_to_string(w, elem) } {
            Some(part) => out.push_str(&part),
            None => {
                w.pop_roots_to(mark);
                return Value::NULL;
            }
        }
        i += 1;
    }

    w.pop_roots_to(mark);
    w.alloc_string(&out)
}

/// Returns a new array containing the elements of `arr` in reverse order.
pub unsafe fn array_reverse(w: &mut OSWorker, arr: Value) -> Value {
    if arr.type_id() != tag::ARRAY {
        return w.alloc_array(0, ptr::null());
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
    let elem_ty = unsafe { (*obj).elem_ty };

    let out = w.alloc_array(len, elem_ty);
    if len > 0 {
        let src_arr = w.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        let (cur_len, src_storage) = unsafe { snapshot_array_len_and_storage(src_arr) };
        let copy_len = cur_len.min(len);
        if copy_len > 0 && !src_storage.is_null() {
            unsafe {
                let src = ArrayStorageObject::data_ptr(src_storage);
                let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
                for i in 0..copy_len {
                    *dst.add(i) = atomic_load_value_relaxed(src.add(copy_len - 1 - i));
                }
                publish_array_len_and_storage(dst_arr, copy_len, (*dst_arr).storage);
            }
        }
    }

    w.pop_roots_to(mark);
    out
}

/// Concatenates two arrays into a newly allocated `ArrayObject`.
pub unsafe fn array_concat(w: &mut OSWorker, a: Value, b: Value) -> Value {
    let mark = w.root_mark();
    let ra = w.push_root(a);
    let rb = w.push_root(b);

    let (len_a, elem_ty) = if a.type_id() == tag::ARRAY {
        let obj = a.as_ptr_unchecked().cast::<ArrayObject>();
        let (l, _) = unsafe { snapshot_array_len_and_storage(obj) };
        (l, unsafe { (*obj).elem_ty })
    } else {
        (0, ptr::null())
    };
    let len_b = if b.type_id() == tag::ARRAY {
        let obj = b.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe { snapshot_array_len_and_storage(obj).0 }
    } else {
        0
    };
    let total = len_a.checked_add(len_b).expect("array length overflow");

    let out = w.alloc_array(total, elem_ty);
    if total > 0 {
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        unsafe {
            let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
            let mut written = 0usize;
            if len_a > 0 {
                let src_a = w.get_root(ra).as_ptr_unchecked().cast::<ArrayObject>();
                let (cur_a, storage_a) = snapshot_array_len_and_storage(src_a);
                let n_a = cur_a.min(len_a);
                if n_a > 0 && !storage_a.is_null() {
                    let src = ArrayStorageObject::data_ptr(storage_a);
                    for i in 0..n_a {
                        *dst.add(written) = atomic_load_value_relaxed(src.add(i));
                        written += 1;
                    }
                }
            }
            if len_b > 0 {
                let src_b = w.get_root(rb).as_ptr_unchecked().cast::<ArrayObject>();
                let (cur_b, storage_b) = snapshot_array_len_and_storage(src_b);
                let n_b = cur_b.min(len_b);
                if n_b > 0 && !storage_b.is_null() {
                    let src = ArrayStorageObject::data_ptr(storage_b);
                    for i in 0..n_b {
                        *dst.add(written) = atomic_load_value_relaxed(src.add(i));
                        written += 1;
                    }
                }
            }
            publish_array_len_and_storage(dst_arr, written, (*dst_arr).storage);
        }
    }

    w.pop_roots_to(mark);
    out
}

// ============================================================================
// Map operations (27-bit Header Seqlock Reads + Lock-Serialized Writes)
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
        tag::BYTES => match (unsafe { read_bytes_slice(a) }, unsafe {
            read_bytes_slice(b)
        }) {
            (Some(sa), Some(sb)) => sa == sb,
            _ => false,
        },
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

/// Probes a **locked** `MapObject` for `key` with precomputed `hash`.
///
/// Returns `Ok((entry_index, bucket_index))` if found, or `Err(first_insert_bucket_idx)` if absent.
unsafe fn map_probe_locked(
    map: *mut MapObject,
    key: Value,
    hash: u64,
) -> Result<(usize, usize), usize> {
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
        let slot = unsafe { (&*buckets.add(bucket).cast::<AtomicI32>()).load(Ordering::Relaxed) };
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
            let occupied = unsafe {
                (&*(&raw const (*entry).occupied).cast::<AtomicU64>()).load(Ordering::Relaxed)
            };
            let entry_hash = unsafe {
                (&*(&raw const (*entry).hash).cast::<AtomicU64>()).load(Ordering::Relaxed)
            };
            if occupied != 0
                && entry_hash == hash
                && unsafe { map_key_eq(atomic_load_value_relaxed(&raw const (*entry).key), key) }
            {
                return Ok((entry_idx, bucket));
            }
        }
        bucket = (bucket + 1) & mask;
    }
}

/// Optimistic lock-free probe executed inside a seqlock reader window.
///
/// Uses atomic relaxed loads throughout and defends against any transient
/// inconsistent `(index, entries)` state seen mid-rehash:
enum MapProbeOutcome {
    Found(Value),
    NotFound,
    Retry,
}

/// Speculative single probe attempt under a seqlock read snapshot.
///
/// All loads are `Relaxed` and bounds/invariant-checked because a concurrent
/// writer may be mutating the map; the caller validates `h1 == h2` after an
/// `Acquire` fence before trusting the result.
unsafe fn map_probe_seqlock_attempt(
    map: *const MapObject,
    key: Value,
    hash: u64,
) -> MapProbeOutcome {
    let len = unsafe { (&*(&raw const (*map).len).cast::<AtomicUsize>()).load(Ordering::Relaxed) };
    // Atomically snapshot `(entries, index)` together via 128-bit load + Acquire
    // fence so readers never observe a mismatched `(new_index, old_entries)` pair
    // or unpublished backing objects after a concurrent rehash.
    let (entries_addr, index_addr) =
        unsafe { atomic_load_u128_relaxed((&raw const (*map).entries).cast::<u128>()) };
    fence(Ordering::Acquire);

    if len == 0 || index_addr == 0 || entries_addr == 0 {
        return MapProbeOutcome::NotFound;
    }

    let index = index_addr as *mut MapIndexObject;
    let entries_obj = entries_addr as *mut MapEntriesObject;
    let bucket_count = unsafe {
        (&*(&raw const (*index).bucket_count).cast::<AtomicUsize>()).load(Ordering::Relaxed)
    };
    let entries_cap = unsafe {
        (&*(&raw const (*entries_obj).cap).cast::<AtomicUsize>()).load(Ordering::Relaxed)
    };

    if bucket_count < 2 || !bucket_count.is_power_of_two() || entries_cap == 0 {
        return MapProbeOutcome::Retry;
    }

    let mask = bucket_count - 1;
    let buckets = unsafe { MapIndexObject::buckets_ptr(index) };
    let entries = unsafe { MapEntriesObject::entries_ptr(entries_obj) };

    #[allow(clippy::cast_possible_truncation)]
    let mut bucket = (hash as usize) & mask;
    for _ in 0..bucket_count {
        let slot = unsafe { (&*buckets.add(bucket).cast::<AtomicI32>()).load(Ordering::Acquire) };
        if slot == MAP_BUCKET_EMPTY {
            return MapProbeOutcome::NotFound;
        }
        if slot != MAP_BUCKET_TOMBSTONE {
            let Ok(entry_idx) = usize::try_from(slot) else {
                return MapProbeOutcome::Retry;
            };
            if entry_idx >= entries_cap {
                // Transient inconsistent (new_index, old_entries) pair -> retry seqlock.
                return MapProbeOutcome::Retry;
            }
            let entry = unsafe { entries.add(entry_idx) };
            let occupied = unsafe {
                (&*(&raw const (*entry).occupied).cast::<AtomicU64>()).load(Ordering::Relaxed)
            };
            let entry_hash = unsafe {
                (&*(&raw const (*entry).hash).cast::<AtomicU64>()).load(Ordering::Relaxed)
            };
            if occupied != 0 && entry_hash == hash {
                let entry_key = unsafe { atomic_load_value_relaxed(&raw const (*entry).key) };
                if unsafe { map_key_eq(entry_key, key) } {
                    let entry_val = unsafe { atomic_load_value_relaxed(&raw const (*entry).val) };
                    return MapProbeOutcome::Found(entry_val);
                }
            }
        }
        bucket = (bucket + 1) & mask;
    }

    // Probed every bucket without finding EMPTY -> writer was mid-mutation; retry.
    MapProbeOutcome::Retry
}

/// 27-bit header seqlock map lookup: zero atomic writes on uncontended reads,
/// safepoint-aware backoff on writer contention.
unsafe fn map_lookup_seqlock(
    worker: &mut OSWorker,
    r_map: usize,
    r_key: usize,
    hash: u64,
) -> Option<Value> {
    let mut spins: u32 = 0;
    loop {
        let map_ptr = worker
            .get_root(r_map)
            .as_ptr_unchecked()
            .cast::<MapObject>();
        let hdr_atom = unsafe { &*(map_ptr.cast::<AtomicUsize>()) };
        let h1 = hdr_atom.load(Ordering::Acquire);
        if (h1 & LOCK_BIT) != 0 {
            spins = spins.wrapping_add(1);
            if spins < 16 {
                std::hint::spin_loop();
            } else {
                worker.poll_safepoint();
                std::thread::yield_now();
                spins = 0;
            }
            continue;
        }

        let key = worker.get_root(r_key);
        let attempt = unsafe { map_probe_seqlock_attempt(map_ptr, key, hash) };
        // Acquire fence prevents any relaxed read inside `attempt` from reordering after `h2`.
        fence(Ordering::Acquire);
        let h2 = hdr_atom.load(Ordering::Relaxed);
        if h1 == h2 {
            match attempt {
                MapProbeOutcome::Found(val) => return Some(val),
                MapProbeOutcome::NotFound => return None,
                MapProbeOutcome::Retry => {}
            }
        }

        spins = spins.wrapping_add(1);
        if spins < 16 {
            std::hint::spin_loop();
        } else {
            worker.poll_safepoint();
            std::thread::yield_now();
            spins = 0;
        }
    }
}

/// Returns the number of live entries in a `MapObject` (lock-free `Acquire` load).
pub unsafe fn map_len(map: Value) -> i64 {
    if map.type_id() != tag::MAP {
        return 0;
    }
    let obj = map.as_ptr_unchecked().cast::<MapObject>();
    let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicUsize>()).load(Ordering::Acquire) };
    #[allow(clippy::cast_possible_wrap)]
    {
        len as i64
    }
}

/// Returns `true` if `map` contains `key` (27-bit header seqlock read).
pub unsafe fn map_has(w: &mut OSWorker, map: Value, key: Value) -> bool {
    if map.type_id() != tag::MAP {
        return false;
    }
    let Ok(hash) = (unsafe { hash_value(w, key) }) else {
        return false;
    };
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let found = unsafe { map_lookup_seqlock(w, r_map, r_key, hash).is_some() };
    w.pop_roots_to(mark);
    found
}

/// Looks up `key` in `map`, returning `Value::NULL` if absent (27-bit header seqlock read).
pub unsafe fn map_get_or_null(w: &mut OSWorker, map: Value, key: Value) -> Value {
    if map.type_id() != tag::MAP {
        return Value::NULL;
    }
    let Ok(hash) = (unsafe { hash_value(w, key) }) else {
        return Value::NULL;
    };
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let val = unsafe { map_lookup_seqlock(w, r_map, r_key, hash).unwrap_or(Value::NULL) };
    w.pop_roots_to(mark);
    val
}

/// Looks up `key` in `map` via seqlock; throws an exception if absent or unhashable.
pub unsafe fn map_get(w: &mut OSWorker, map: Value, key: Value) -> Value {
    if map.type_id() != tag::MAP {
        w.throw_message("TypeError: expected map");
        return Value::NULL;
    }
    let hash = match unsafe { hash_value(w, key) } {
        Ok(h) => h,
        Err(err) => {
            w.throw_message(&err);
            return Value::NULL;
        }
    };
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    if let Some(found) = unsafe { map_lookup_seqlock(w, r_map, r_key, hash) } {
        w.pop_roots_to(mark);
        return found;
    }
    let cur_key = w.get_root(r_key);
    w.pop_roots_to(mark);
    let k_str =
        unsafe { format_value_to_string(w, cur_key) }.unwrap_or_else(|| "<key>".to_string());
    w.throw_message(&format!("MapKeyNotFound: key `{k_str}` not found"));
    Value::NULL
}

/// Copies live entries from locked `map` into freshly pre-allocated `(new_entries, new_index)`
/// and installs them on `map` using atomic stores (while caller holds `LOCK_BIT`).
unsafe fn map_install_rehashed_locked(
    map: *mut MapObject,
    new_entries: *mut MapEntriesObject,
    new_index: *mut MapIndexObject,
    new_cap: usize,
) {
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

        // Publish `(new_entries, new_index)` atomically in ONE 128-bit publication-safe
        // store (`entries` at +48 and `index` at +56 are 16-byte aligned; `dmb ishst ; stp`
        // orders all prior backing writes before publishing both pointers together).
        atomic_store_u128_pub(
            (&raw mut (*map).entries).cast::<u128>(),
            new_entries as u64,
            new_index as u64,
        );
        (&*(&raw const (*map).cap).cast::<AtomicUsize>()).store(new_cap, Ordering::Release);
        (&*(&raw const (*map).used).cast::<AtomicUsize>()).store(new_used, Ordering::Release);
        (&*(&raw const (*map).len).cast::<AtomicUsize>()).store(new_used, Ordering::Release);
    }
}

/// Inserts or updates `(key, val)` in `map` while preserving insertion order.
///
/// Uses `ObjectHeader::LOCK_BIT` for writer serialization, optimistic pre-allocation
/// (NEVER allocates or triggers GC while holding `LOCK_BIT`), and bumps the 27-bit
/// seqlock version counter on unlock.
pub unsafe fn map_set(w: &mut OSWorker, map: Value, key: Value, val: Value) {
    if map.type_id() != tag::MAP {
        w.throw_message("TypeError: expected map for set");
        return;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let r_val = w.push_root(val);

    let hash = match unsafe { hash_value(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(err) => {
            w.pop_roots_to(mark);
            w.throw_message(&err);
            return;
        }
    };

    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cap = unsafe { (*obj).cap };
        let entries_ptr = unsafe { (*obj).entries };
        let index_ptr = unsafe { (*obj).index };

        // Case 1: uninitialized map -> pre-allocate outside LOCK_BIT.
        if cap == 0 || entries_ptr.is_null() || index_ptr.is_null() {
            unsafe { unlock_container(obj) };
            let init_cap = 4usize;
            let new_entries = w.alloc_map_entries(init_cap);
            let r_entries = w.push_root(Value::ptr(tag::MAP_ENTRIES, new_entries.cast::<u8>()));
            let new_index = w.alloc_map_index((init_cap * 2).next_power_of_two());
            let r_index = w.push_root(Value::ptr(tag::MAP_INDEX, new_index.cast::<u8>()));

            let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
            if unsafe { (*obj).cap == 0 || (*obj).entries.is_null() || (*obj).index.is_null() } {
                let ne = w
                    .get_root(r_entries)
                    .as_ptr_unchecked()
                    .cast::<MapEntriesObject>();
                let ni = w
                    .get_root(r_index)
                    .as_ptr_unchecked()
                    .cast::<MapIndexObject>();
                unsafe {
                    map_install_rehashed_locked(obj, ne, ni, init_cap);
                    unlock_map_bump_version(obj);
                }
            } else {
                unsafe { unlock_container(obj) };
            }
            w.pop_roots_to(r_entries);
            continue;
        }

        // Case 2: probe existing entries under LOCK_BIT.
        let cur_key = w.get_root(r_key);
        match unsafe { map_probe_locked(obj, cur_key, hash) } {
            Ok((existing_idx, _bucket)) => {
                let cur_val = w.get_root(r_val);
                unsafe {
                    atomic_store_value_pub(
                        &raw mut (*MapEntriesObject::entries_ptr((*obj).entries).add(existing_idx))
                            .val,
                        cur_val,
                    );
                    unlock_map_bump_version(obj);
                }
                w.pop_roots_to(mark);
                return;
            }
            Err(bucket) => {
                let used = unsafe { (*obj).used };
                let live = unsafe { (*obj).len };
                let bucket_count = unsafe { (*(*obj).index).bucket_count };

                // Check load factor / capacity: if rehash needed, release LOCK_BIT first!
                if used >= cap || (used + 1) * 10 > bucket_count * 7 {
                    let next_cap = if live * 2 >= cap {
                        cap.saturating_mul(2).max(4)
                    } else {
                        cap.max(4)
                    };
                    unsafe { unlock_container(obj) };

                    if next_cap > (i32::MAX as usize) {
                        w.pop_roots_to(mark);
                        w.throw_message("MapCapacityExceeded: map exceeds maximum entry count");
                        return;
                    }

                    let new_entries = w.alloc_map_entries(next_cap);
                    let r_entries =
                        w.push_root(Value::ptr(tag::MAP_ENTRIES, new_entries.cast::<u8>()));
                    let new_index = w.alloc_map_index((next_cap * 2).next_power_of_two());
                    let r_index = w.push_root(Value::ptr(tag::MAP_INDEX, new_index.cast::<u8>()));

                    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
                    let cur_used = unsafe { (*obj).used };
                    let cur_cap = unsafe { (*obj).cap };
                    let cur_live = unsafe { (*obj).len };
                    let cur_buckets = unsafe { (*(*obj).index).bucket_count };

                    if cur_used >= cur_cap || (cur_used + 1) * 10 > cur_buckets * 7 {
                        if cur_live < next_cap {
                            let ne = w
                                .get_root(r_entries)
                                .as_ptr_unchecked()
                                .cast::<MapEntriesObject>();
                            let ni = w
                                .get_root(r_index)
                                .as_ptr_unchecked()
                                .cast::<MapIndexObject>();
                            unsafe {
                                map_install_rehashed_locked(obj, ne, ni, next_cap);
                                unlock_map_bump_version(obj);
                            }
                        } else {
                            // Another thread grew even further; unlock and retry with fresh capacity.
                            unsafe { unlock_container(obj) };
                        }
                    } else {
                        // Another thread already rehashed; unlock and retry insert cleanly.
                        unsafe { unlock_container(obj) };
                    }
                    w.pop_roots_to(r_entries);
                    continue;
                }

                // Direct insert into available slot under LOCK_BIT.
                let Ok(entry_i32) = i32::try_from(used) else {
                    unsafe { unlock_container(obj) };
                    w.pop_roots_to(mark);
                    w.throw_message("MapCapacityExceeded: map entry index exceeds i32::MAX");
                    return;
                };
                let cur_val = w.get_root(r_val);
                unsafe {
                    let entry = MapEntriesObject::entries_ptr((*obj).entries).add(used);
                    atomic_store_value_pub(&raw mut (*entry).key, cur_key);
                    atomic_store_value_pub(&raw mut (*entry).val, cur_val);
                    (&*(&raw const (*entry).hash).cast::<AtomicU64>())
                        .store(hash, Ordering::Relaxed);
                    (&*(&raw const (*entry).occupied).cast::<AtomicU64>())
                        .store(1, Ordering::Release);
                    // Order `entry.{key, val, hash, occupied}` before publishing the bucket index.
                    fence(Ordering::Release);
                    (&*MapIndexObject::buckets_ptr((*obj).index)
                        .add(bucket)
                        .cast::<AtomicI32>())
                        .store(entry_i32, Ordering::Release);
                    (&*(&raw const (*obj).used).cast::<AtomicUsize>())
                        .store(used + 1, Ordering::Release);
                    (&*(&raw const (*obj).len).cast::<AtomicUsize>())
                        .store(live + 1, Ordering::Release);
                    unlock_map_bump_version(obj);
                }
                w.pop_roots_to(mark);
                return;
            }
        }
    }
}

/// Removes `key` from `map`, returning the removed value or `Value::NULL` if absent.
pub unsafe fn map_remove(w: &mut OSWorker, map: Value, key: Value) -> Value {
    if map.type_id() != tag::MAP {
        w.throw_message("TypeError: expected map for remove");
        return Value::NULL;
    }
    let Ok(hash) = (unsafe { hash_value(w, key) }) else {
        return Value::NULL;
    };
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);

    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    if unsafe { (*obj).len == 0 || (*obj).index.is_null() || (*obj).entries.is_null() } {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    }

    let cur_key = w.get_root(r_key);
    let removed = match unsafe { map_probe_locked(obj, cur_key, hash) } {
        Ok((entry_idx, bucket)) => unsafe {
            let entry = MapEntriesObject::entries_ptr((*obj).entries).add(entry_idx);
            let old_val = atomic_load_value_relaxed(&raw const (*entry).val);
            (&*(&raw const (*entry).occupied).cast::<AtomicU64>()).store(0, Ordering::Relaxed);
            atomic_store_value_pub(&raw mut (*entry).key, Value::NULL);
            atomic_store_value_pub(&raw mut (*entry).val, Value::NULL);
            (&*MapIndexObject::buckets_ptr((*obj).index)
                .add(bucket)
                .cast::<AtomicI32>())
                .store(MAP_BUCKET_TOMBSTONE, Ordering::Relaxed);
            let new_len = (*obj).len.saturating_sub(1);
            (&*(&raw const (*obj).len).cast::<AtomicUsize>()).store(new_len, Ordering::Relaxed);
            unlock_map_bump_version(obj);
            old_val
        },
        Err(_) => {
            unsafe { unlock_container(obj) };
            Value::NULL
        }
    };

    w.pop_roots_to(mark);
    removed
}

/// Returns an `ArrayObject` containing all live keys in insertion order.
///
/// Pre-allocates the output array outside `LOCK_BIT`, then takes a consistent
/// snapshot under a brief `LOCK_BIT` critical section (retrying if the map grew
/// concurrently between pre-allocation and lock acquisition).
pub unsafe fn map_keys(w: &mut OSWorker, map: Value) -> Value {
    if map.type_id() != tag::MAP {
        return w.alloc_array(0, ptr::null());
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = w.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
        let len =
            unsafe { (&*(&raw const (*obj).len).cast::<AtomicUsize>()).load(Ordering::Acquire) };
        let key_ty = unsafe { (*obj).key_ty };

        let out = w.alloc_array(len, key_ty);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len };
        let dst_arr = w.get_root(r_out).as_ptr_unchecked().cast::<ArrayObject>();
        let dst_cap = unsafe {
            let st = (*dst_arr).storage;
            if st.is_null() { 0 } else { (*st).cap }
        };

        if cur_len > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            let entries = (*cur_map).entries;
            if cur_len > 0 && !entries.is_null() {
                let limit = (*cur_map).used.min((*entries).cap);
                let src = MapEntriesObject::entries_ptr(entries);
                let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
                let mut written = 0usize;
                for i in 0..limit {
                    if written >= dst_cap {
                        break;
                    }
                    let entry_ptr = src.add(i);
                    if (*entry_ptr).occupied != 0 {
                        *dst.add(written) = atomic_load_value_relaxed(&raw const (*entry_ptr).key);
                        written += 1;
                    }
                }
                publish_array_len_and_storage(dst_arr, written, (*dst_arr).storage);
            }
            unlock_container(cur_map);
        }

        let res = w.get_root(r_out);
        w.pop_roots_to(mark);
        return res;
    }
}

/// Returns an `ArrayObject` containing all live values in insertion order.
///
/// Pre-allocates the output array outside `LOCK_BIT`, then takes a consistent
/// snapshot under a brief `LOCK_BIT` critical section (retrying if the map grew
/// concurrently between pre-allocation and lock acquisition).
pub unsafe fn map_values(w: &mut OSWorker, map: Value) -> Value {
    if map.type_id() != tag::MAP {
        return w.alloc_array(0, ptr::null());
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = w.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
        let len =
            unsafe { (&*(&raw const (*obj).len).cast::<AtomicUsize>()).load(Ordering::Acquire) };
        let val_ty = unsafe { (*obj).val_ty };

        let out = w.alloc_array(len, val_ty);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len };
        let dst_arr = w.get_root(r_out).as_ptr_unchecked().cast::<ArrayObject>();
        let dst_cap = unsafe {
            let st = (*dst_arr).storage;
            if st.is_null() { 0 } else { (*st).cap }
        };

        if cur_len > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            let entries = (*cur_map).entries;
            if cur_len > 0 && !entries.is_null() {
                let limit = (*cur_map).used.min((*entries).cap);
                let src = MapEntriesObject::entries_ptr(entries);
                let dst = ArrayStorageObject::data_ptr((*dst_arr).storage);
                let mut written = 0usize;
                for i in 0..limit {
                    if written >= dst_cap {
                        break;
                    }
                    let entry_ptr = src.add(i);
                    if (*entry_ptr).occupied != 0 {
                        *dst.add(written) = atomic_load_value_relaxed(&raw const (*entry_ptr).val);
                        written += 1;
                    }
                }
                publish_array_len_and_storage(dst_arr, written, (*dst_arr).storage);
            }
            unlock_container(cur_map);
        }

        let res = w.get_root(r_out);
        w.pop_roots_to(mark);
        return res;
    }
}

// ============================================================================
// Structural Equality & Runtime Type Tests
// ============================================================================

/// Structural equality between any two BAML [`Value`]s, dispatching to
/// `ClassObject::eq_fn` when defined and guarded against cycles.
pub unsafe fn value_eq(w: &mut OSWorker, lhs: Value, rhs: Value) -> bool {
    unsafe { value_eq_depth(w, lhs, rhs, 0) }
}

unsafe fn value_eq_depth(w: &mut OSWorker, lhs: Value, rhs: Value, depth: usize) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        w.throw_message("RecursionError: maximum recursion depth exceeded in structural equality");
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
        tag::BIGINT => bigint_to_i128(lhs) == bigint_to_i128(rhs),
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
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);

            let la = lhs.as_ptr_unchecked().cast::<InstanceObject>();
            let rb_ptr = rhs.as_ptr_unchecked().cast::<InstanceObject>();
            let ca = unsafe { (*la).class };
            let cb = unsafe { (*rb_ptr).class };
            if ca != cb {
                w.pop_roots_to(mark);
                return false;
            }
            if let Some(eq_fn) = unsafe { (*ca).eq_fn } {
                let mut out = Value::NULL;
                let (lh, lp) = w.get_root(rl).to_parts();
                let (rh, rp) = w.get_root(rr).to_parts();
                let w_ptr = ptr::from_mut(w).cast::<c_void>();
                unsafe { eq_fn(w_ptr, lh, lp, rh, rp, &raw mut out) };
                w.pop_roots_to(mark);
                return out.as_bool().unwrap_or(false);
            }
            let generic_count = unsafe { (*ca).generic_count as usize };
            let field_count = unsafe { (*ca).field_count as usize };
            for i in 0..field_count {
                let cur_l = w.get_root(rl).as_ptr_unchecked().cast::<InstanceObject>();
                let cur_r = w.get_root(rr).as_ptr_unchecked().cast::<InstanceObject>();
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
                if !unsafe { value_eq_depth(w, vl, vr, depth + 1) } {
                    w.pop_roots_to(mark);
                    return false;
                }
            }
            w.pop_roots_to(mark);
            true
        }
        tag::ARRAY => {
            if lhs.payload.0 == rhs.payload.0 {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let mut i = 0usize;
            loop {
                let cur_l = w.get_root(rl).as_ptr_unchecked().cast::<ArrayObject>();
                let cur_r = w.get_root(rr).as_ptr_unchecked().cast::<ArrayObject>();
                let (len_l, sl) = unsafe { snapshot_array_len_and_storage(cur_l) };
                let (len_r, sr) = unsafe { snapshot_array_len_and_storage(cur_r) };
                if len_l != len_r {
                    w.pop_roots_to(mark);
                    return false;
                }
                if i >= len_l {
                    break;
                }
                if sl.is_null() || sr.is_null() {
                    w.pop_roots_to(mark);
                    return false;
                }
                let vl =
                    unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(sl).add(i)) };
                let vr =
                    unsafe { atomic_load_value_relaxed(ArrayStorageObject::data_ptr(sr).add(i)) };
                if !unsafe { value_eq_depth(w, vl, vr, depth + 1) } {
                    w.pop_roots_to(mark);
                    return false;
                }
                i += 1;
            }
            w.pop_roots_to(mark);
            true
        }
        tag::MAP => {
            if lhs.payload.0 == rhs.payload.0 {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let cur_l = w.get_root(rl).as_ptr_unchecked().cast::<MapObject>();
            let cur_r = w.get_root(rr).as_ptr_unchecked().cast::<MapObject>();
            let len_l = unsafe {
                (&*(&raw const (*cur_l).len).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            let len_r = unsafe {
                (&*(&raw const (*cur_r).len).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            if len_l != len_r {
                w.pop_roots_to(mark);
                return false;
            }
            let entries_addr = unsafe {
                (&*(&raw const (*cur_l).entries).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            let used = unsafe {
                (&*(&raw const (*cur_l).used).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            if entries_addr != 0 && used > 0 {
                let entries_obj = entries_addr as *mut MapEntriesObject;
                let limit = used.min(unsafe { (*entries_obj).cap });
                let r_entries = w.push_root(Value::ptr(tag::MAP_ENTRIES, entries_obj.cast::<u8>()));
                for i in 0..limit {
                    let cur_entries = w
                        .get_root(r_entries)
                        .as_ptr_unchecked()
                        .cast::<MapEntriesObject>();
                    let entry_ptr = unsafe { MapEntriesObject::entries_ptr(cur_entries).add(i) };
                    let occupied = unsafe {
                        (&*(&raw const (*entry_ptr).occupied).cast::<AtomicU64>())
                            .load(Ordering::Acquire)
                    };
                    if occupied == 0 {
                        continue;
                    }
                    let entry_key =
                        unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                    let entry_val =
                        unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                    let r_ek = w.push_root(entry_key);
                    let r_ev = w.push_root(entry_val);
                    let Ok(hash) = (unsafe { hash_value(w, w.get_root(r_ek)) }) else {
                        w.pop_roots_to(mark);
                        return false;
                    };
                    let Some(other_val) = (unsafe { map_lookup_seqlock(w, rr, r_ek, hash) }) else {
                        w.pop_roots_to(mark);
                        return false;
                    };
                    let ev = w.get_root(r_ev);
                    w.pop_roots_to(r_ek);
                    if !unsafe { value_eq_depth(w, ev, other_val, depth + 1) } {
                        w.pop_roots_to(mark);
                        return false;
                    }
                }
            }
            w.pop_roots_to(mark);
            true
        }
        tag::TUPLE => {
            if lhs.payload.0 == rhs.payload.0 {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let lt = lhs.as_ptr_unchecked().cast::<TupleObject>();
            let rt = rhs.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*lt).len };
            if len != unsafe { (*rt).len } {
                w.pop_roots_to(mark);
                return false;
            }
            for i in 0..len {
                let cur_l = w.get_root(rl).as_ptr_unchecked().cast::<TupleObject>();
                let cur_r = w.get_root(rr).as_ptr_unchecked().cast::<TupleObject>();
                let vl = unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(cur_l).add(i)) };
                let vr = unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(cur_r).add(i)) };
                if !unsafe { value_eq_depth(w, vl, vr, depth + 1) } {
                    w.pop_roots_to(mark);
                    return false;
                }
            }
            w.pop_roots_to(mark);
            true
        }
        tag::BYTES => match (unsafe { read_bytes_slice(lhs) }, unsafe {
            read_bytes_slice(rhs)
        }) {
            (Some(sl), Some(sr)) => sl == sr,
            _ => false,
        },
        _ => lhs.payload.0 == rhs.payload.0,
    }
}

/// Checks whether `val` satisfies `ty` at runtime (BAML `is` operator).
pub unsafe fn is_type(w: &mut OSWorker, val: Value, ty: *const TypeObject) -> bool {
    unsafe { is_type_depth(w, val, ty, 0) }
}

unsafe fn is_type_depth(w: &mut OSWorker, val: Value, ty: *const TypeObject, depth: usize) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        return false;
    }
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
            unsafe { resolve_interface_rule_depth(w, val, iface, depth + 1).is_some() }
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
            unsafe { is_type_depth(w, val, inner, depth + 1) }
        }
        TypeKind::Union => {
            let args_len = unsafe { (*ty).args_len };
            let args_ptr = unsafe { (*ty).args_ptr };
            if args_ptr.is_null() {
                return false;
            }
            for i in 0..args_len {
                let member = unsafe { *args_ptr.add(i) };
                if unsafe { is_type_depth(w, val, member, depth + 1) } {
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
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if len > 0 && storage.is_null() {
                return false;
            }
            for i in 0..len {
                let elem = unsafe {
                    atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i))
                };
                if !unsafe { is_type_depth(w, elem, elem_ty, depth + 1) } {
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
            let entries_addr = unsafe {
                (&*(&raw const (*map).entries).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            let used = unsafe {
                (&*(&raw const (*map).used).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            if used == 0 || entries_addr == 0 {
                return true;
            }
            let entries_obj = entries_addr as *mut MapEntriesObject;
            let limit = used.min(unsafe { (*entries_obj).cap });
            let entries = unsafe { MapEntriesObject::entries_ptr(entries_obj) };
            for i in 0..limit {
                let entry_ptr = unsafe { entries.add(i) };
                let occupied = unsafe {
                    (&*(&raw const (*entry_ptr).occupied).cast::<AtomicU64>())
                        .load(Ordering::Acquire)
                };
                if occupied == 0 {
                    continue;
                }
                let entry_key = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                let entry_val = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                if !unsafe { is_type_depth(w, entry_key, key_ty, depth + 1) }
                    || !unsafe { is_type_depth(w, entry_val, val_ty, depth + 1) }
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
                if !unsafe { is_type_depth(w, elem, elem_ty, depth + 1) } {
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
    w: &mut OSWorker,
    val: Value,
    iface: *const InterfaceObject,
) -> Option<*const ImplRuleDesc> {
    unsafe { resolve_interface_rule_depth(w, val, iface, 0) }
}

unsafe fn resolve_interface_rule_depth(
    w: &mut OSWorker,
    val: Value,
    iface: *const InterfaceObject,
    depth: usize,
) -> Option<*const ImplRuleDesc> {
    if depth >= MAX_RECURSION_DEPTH || iface.is_null() {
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
        if !for_ty.is_null() && unsafe { is_type_depth(w, val, for_ty, depth + 1) } {
            return Some(rule);
        }
    }
    None
}

/// Dispatches an interface method call on `receiver` via `iface`'s implementation rules,
/// rooting every non-`OMITTED` entry in the argument buffer in place across GC.
/// Resolves the [`TrampolineFn`] pointer for an interface virtual call without
/// invoking it, keeping zero Rust frames on `BexTaskStack` when the target
/// method suspends or migrates across `OSWorker`s.
///
/// Returns null (with `w.has_exception() == true`) if no implementation exists.
pub unsafe fn resolve_virtual_trampoline(
    w: &mut OSWorker,
    receiver: Value,
    iface: *const InterfaceObject,
    method_idx: u32,
) -> *const c_void {
    let idx = method_idx as usize;
    let fn_ptr = if let Some(rule) = unsafe { resolve_interface_rule(w, receiver, iface) } {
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
        w.throw_message(&format!(
            "VirtualCallError: no implementation of `{iface_name}` method #{method_idx}"
        ));
    }
    fn_ptr.cast::<c_void>()
}

pub unsafe fn virtual_call(
    w: &mut OSWorker,
    receiver: Value,
    iface: *const InterfaceObject,
    method_idx: u32,
    args: &[Value],
) -> Value {
    let fn_ptr = unsafe { resolve_virtual_trampoline(w, receiver, iface, method_idx) };
    if fn_ptr.is_null() {
        return Value::NULL;
    }

    let mut full_args = Vec::with_capacity(args.len() + 1);
    full_args.push(receiver);
    full_args.extend_from_slice(args);

    let ext_mark = w.external_root_mark();
    let args_len = full_args.len();
    let base = full_args.as_mut_ptr();
    for i in 0..args_len {
        let slot_ptr = unsafe { base.add(i) };
        if unsafe { !(*slot_ptr).is_omitted() } {
            unsafe { w.push_external_value_root(slot_ptr) };
        }
    }

    let args_ptr = base.cast_const();
    let mut out = Value::NULL;
    let trampoline: TrampolineFn = unsafe { std::mem::transmute(fn_ptr) };
    let w_ptr = ptr::from_mut(w).cast::<c_void>();
    unsafe { trampoline(w_ptr, args_ptr, args_len, &raw mut out) };

    w.pop_external_roots_to(ext_mark);
    drop(full_args);
    out
}

/// Reads an interface field from `receiver` via `iface`'s rule `field_offsets_ptr`.
pub unsafe fn virtual_field_get(
    w: &mut OSWorker,
    receiver: Value,
    iface: *const InterfaceObject,
    field_idx: u32,
) -> Value {
    if receiver.type_id() != tag::INSTANCE {
        w.throw_message("VirtualFieldError: receiver is not a class instance");
        return Value::NULL;
    }
    let Some(rule) = (unsafe { resolve_interface_rule(w, receiver, iface) }) else {
        w.throw_message("VirtualFieldError: receiver does not implement interface");
        return Value::NULL;
    };
    let f_count = unsafe { (*rule).field_count };
    let f_ptr = unsafe { (*rule).field_offsets_ptr };
    if (field_idx as usize) >= f_count || f_ptr.is_null() {
        w.throw_message("VirtualFieldError: field index out of range");
        return Value::NULL;
    }
    let slot_idx = unsafe { *f_ptr.add(field_idx as usize) as usize };
    let inst = receiver.as_ptr_unchecked().cast::<InstanceObject>();
    let slot_count = unsafe { (*(*inst).class).slot_count() };
    if slot_idx >= slot_count {
        w.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
        return Value::NULL;
    }
    unsafe { atomic_load_value_relaxed(InstanceObject::slots_ptr(inst).add(slot_idx)) }
}

/// Writes an interface field on `receiver` via `iface`'s rule `field_offsets_ptr`.
pub unsafe fn virtual_field_set(
    w: &mut OSWorker,
    receiver: Value,
    iface: *const InterfaceObject,
    field_idx: u32,
    val: Value,
) {
    if receiver.type_id() != tag::INSTANCE {
        w.throw_message("VirtualFieldError: receiver is not a class instance");
        return;
    }
    let Some(rule) = (unsafe { resolve_interface_rule(w, receiver, iface) }) else {
        w.throw_message("VirtualFieldError: receiver does not implement interface");
        return;
    };
    let f_count = unsafe { (*rule).field_count };
    let f_ptr = unsafe { (*rule).field_offsets_ptr };
    if (field_idx as usize) >= f_count || f_ptr.is_null() {
        w.throw_message("VirtualFieldError: field index out of range");
        return;
    }
    let slot_idx = unsafe { *f_ptr.add(field_idx as usize) as usize };
    let inst = receiver.as_ptr_unchecked().cast::<InstanceObject>();
    let slot_count = unsafe { (*(*inst).class).slot_count() };
    if slot_idx >= slot_count {
        w.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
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
    worker: *mut OSWorker,
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        string_concat(
            &mut *worker,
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
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let val = unsafe {
        string_slice(
            &mut *worker,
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

/// Converts any BAML [`Value`] into a newly allocated string in `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_to_string(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let res = match unsafe { format_value_to_string(w, Value::from_parts(val_hdr, val_pay)) } {
        Some(s) => w.alloc_string(&s),
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Converts any BAML [`Value`] into a newly allocated string structurally,
/// skipping any top-level `ToString` hook on `val` itself.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_to_string_default(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let res =
        match unsafe { format_value_to_string_default(w, Value::from_parts(val_hdr, val_pay)) } {
            Some(s) => w.alloc_string(&s),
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

/// Wait-free bounds-checked array read into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_get(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    index: i64,
    out: *mut Value,
) {
    let val = unsafe { array_get(&mut *worker, Value::from_parts(arr_hdr, arr_pay), index) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Bounds-checked array write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_set(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    index: i64,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        array_set(
            &mut *worker,
            Value::from_parts(arr_hdr, arr_pay),
            index,
            Value::from_parts(val_hdr, val_pay),
        );
    }
}

/// Appends a value to an array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_push(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        array_push(
            &mut *worker,
            Value::from_parts(arr_hdr, arr_pay),
            Value::from_parts(val_hdr, val_pay),
        );
    }
}

/// Pops the last element of an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_pop(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { array_pop(&mut *worker, Value::from_parts(arr_hdr, arr_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Slices an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_slice(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let val = unsafe {
        array_slice(
            &mut *worker,
            Value::from_parts(arr_hdr, arr_pay),
            start,
            end,
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Joins an array's elements into a string in `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_join(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    sep_hdr: usize,
    sep_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        array_join(
            &mut *worker,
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
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { array_reverse(&mut *worker, Value::from_parts(arr_hdr, arr_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Concatenates two arrays into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_concat(
    worker: *mut OSWorker,
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        array_concat(
            &mut *worker,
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

/// Returns `true` if `map` contains `key` (27-bit header seqlock read).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_has(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
) -> bool {
    unsafe {
        map_has(
            &mut *worker,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
        )
    }
}

/// Looks up `key` in `map` into `out` without throwing if absent (seqlock read).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_or_null(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        map_get_or_null(
            &mut *worker,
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
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        map_get(
            &mut *worker,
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
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        map_set(
            &mut *worker,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
            Value::from_parts(val_hdr, val_pay),
        );
    }
}

/// Removes `key` from `map`, writing the removed value (or `null`) to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_remove(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        map_remove(
            &mut *worker,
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
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { map_keys(&mut *worker, Value::from_parts(map_hdr, map_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Writes an `ArrayObject` of live map values in insertion order to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_values(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { map_values(&mut *worker, Value::from_parts(map_hdr, map_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Structural equality between two BAML values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_value_eq(
    worker: *mut OSWorker,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
) -> bool {
    unsafe {
        value_eq(
            &mut *worker,
            Value::from_parts(lhs_hdr, lhs_pay),
            Value::from_parts(rhs_hdr, rhs_pay),
        )
    }
}

/// Runtime type test (`x is T`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_is_type(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
) -> bool {
    unsafe { is_type(&mut *worker, Value::from_parts(val_hdr, val_pay), ty) }
}

/// Dispatches an interface method call on `receiver`, writing the result to `out`.
/// C-ABI export resolving a virtual call's `TrampolineFn` pointer without
/// invoking it, so compiled code invokes the trampoline directly with zero Rust
/// frames on `BexTaskStack` across suspension/migration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_resolve(
    worker: *mut OSWorker,
    recv_hdr: usize,
    recv_pay: usize,
    iface: *const InterfaceObject,
    method_idx: u32,
) -> *const c_void {
    unsafe {
        resolve_virtual_trampoline(
            &mut *worker,
            Value::from_parts(recv_hdr, recv_pay),
            iface,
            method_idx,
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_call(
    worker: *mut OSWorker,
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
            &mut *worker,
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
    worker: *mut OSWorker,
    recv_hdr: usize,
    recv_pay: usize,
    iface: *const InterfaceObject,
    field_idx: u32,
    out: *mut Value,
) {
    let val = unsafe {
        virtual_field_get(
            &mut *worker,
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
    worker: *mut OSWorker,
    recv_hdr: usize,
    recv_pay: usize,
    iface: *const InterfaceObject,
    field_idx: u32,
    val_hdr: usize,
    val_pay: usize,
) {
    unsafe {
        virtual_field_set(
            &mut *worker,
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

/// Sets the pending exception on `worker`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_throw(worker: *mut OSWorker, val_hdr: usize, val_pay: usize) {
    unsafe { (*worker).set_exception(Value::from_parts(val_hdr, val_pay)) };
}

/// Sets the pending exception with explicit context / stack-trace value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_rethrow(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    ctx_hdr: usize,
    ctx_pay: usize,
) {
    unsafe {
        (*worker).set_exception_with_context(
            Value::from_parts(val_hdr, val_pay),
            Value::from_parts(ctx_hdr, ctx_pay),
        );
    }
}

/// Returns `1` if `worker` has a pending exception, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_check_exception(worker: *const OSWorker) -> u64 {
    unsafe { (*worker).header.has_exception }
}

/// Clears and returns the pending exception (`1` if present, `0` if none).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_take_exception(
    worker: *mut OSWorker,
    out_value: *mut Value,
    out_context: *mut Value,
) -> u64 {
    if let Some((val, ctx)) = unsafe { (*worker).take_exception() } {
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

/// Raises a runtime panic message with formatted context on `worker`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_panic(worker: *mut OSWorker, msg_ptr: *const u8, msg_len: usize) {
    let w = unsafe { &mut *worker };
    let msg = unsafe { raw_str(msg_ptr, msg_len) };
    let formatted = format!("panic: {msg}");
    let val = w.alloc_string(&formatted);
    // Mark `PANIC_BIT` on the object header (works for both `StringObject` and `ExternalStringObject`).
    unsafe {
        let hdr_ptr = val.as_ptr_unchecked().cast::<ObjectHeader>();
        *hdr_ptr = (*hdr_ptr).with_panic();
    }
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    let (pc, fp, sp) = if w.header.anchor_head.is_null() {
        (0, 0, 0)
    } else {
        unsafe {
            let seg = &*w.header.anchor_head;
            (seg.anchor_pc, seg.anchor_fp, seg.anchor_sp)
        }
    };
    let ctx_str = format!("stack anchor: pc={pc:#x} fp={fp:#x} sp={sp:#x}");
    let ctx = w.alloc_string(&ctx_str);
    let v = w.get_root(r_val);
    w.pop_roots_to(mark);
    w.set_exception_with_context(v, ctx);
}

/// IEEE-754 floating-point remainder (`a % b`).
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_fmod(a: f64, b: f64) -> f64 {
    a % b
}

// ============================================================================
// Core I/O & Environment Natives
// ============================================================================

/// Writes a formatted BAML [`Value`] followed by a newline to stdout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_println(worker: *mut OSWorker, val_hdr: usize, val_pay: usize) {
    let w = unsafe { &mut *worker };
    if let Some(s) = unsafe { format_value_to_string(w, Value::from_parts(val_hdr, val_pay)) } {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.write_all(b"\n");
    }
}

/// Writes a formatted BAML [`Value`] followed by a newline to stderr.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_eprintln(worker: *mut OSWorker, val_hdr: usize, val_pay: usize) {
    let w = unsafe { &mut *worker };
    if let Some(s) = unsafe { format_value_to_string(w, Value::from_parts(val_hdr, val_pay)) } {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(s.as_bytes());
        let _ = err.write_all(b"\n");
    }
}

/// Writes the process `argv` as a freshly allocated `string[]` (`ArrayObject`) into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_argv(worker: *mut OSWorker, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let argv_snapshot = w.runtime.argv_snapshot();
    let mark = w.root_mark();
    let arr = w.alloc_array(argv_snapshot.len(), ptr::null());
    let r_arr = w.push_root(arr);

    for arg in &argv_snapshot {
        let s = w.alloc_string(arg);
        let cur_arr = w.get_root(r_arr);
        unsafe { array_push(w, cur_arr, s) };
    }

    let result = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// Reads an environment variable by BAML string key, writing `string` or `null` to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_env_get(
    worker: *mut OSWorker,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let key = Value::from_parts(key_hdr, key_pay);
    let val = if let Some(name) = unsafe { read_str(key) } {
        match std::env::var(name) {
            Ok(v) => w.alloc_string(&v),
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

// ============================================================================
// Bigint Arithmetic & Conversion Natives (Powering `baml.time.Duration` & `sleep`)
// ============================================================================

/// Extracts a signed `i128` from a `BIGINT` (or `INT`) [`Value`].
#[inline]
pub fn bigint_to_i128(val: Value) -> i128 {
    match val.type_id() {
        tag::INT => i128::from(val.as_int().unwrap_or(0)),
        tag::BIGINT => {
            let ptr = val
                .as_ptr_unchecked()
                .cast::<bex2_heap_types::BigintObject>();
            if ptr.is_null() {
                return 0;
            }
            let neg = unsafe { (*ptr).header.payload_27() != 0 };
            #[allow(clippy::cast_possible_truncation)]
            let count = unsafe { (*ptr).limb_count as usize };
            let limbs = unsafe { bex2_heap_types::BigintObject::limbs_ptr(ptr) };
            let lo = if count >= 1 {
                u128::from(unsafe { *limbs })
            } else {
                0
            };
            let hi = if count >= 2 {
                u128::from(unsafe { *limbs.add(1) })
            } else {
                0
            };
            let mag = lo | (hi << 64);
            if neg {
                #[allow(clippy::cast_possible_wrap)]
                let signed = (mag as i128).wrapping_neg();
                signed
            } else {
                #[allow(clippy::cast_possible_wrap)]
                let signed = mag as i128;
                signed
            }
        }
        _ => 0,
    }
}

/// Allocates a `BigintObject` from a signed 128-bit integer given as its low
/// and high 64-bit halves (bigint literals outside the `i64` range).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_from_i128_parts(
    worker: *mut OSWorker,
    lo: u64,
    hi: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let n = (i128::from(hi) << 64) | i128::from(lo);
    let val = w.alloc_bigint_i128(n);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `BigintObject` from a signed 64-bit integer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_from_i64(worker: *mut OSWorker, n: i64, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let val = w.alloc_bigint_i128(i128::from(n));
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Evaluates a `Bigint` binary arithmetic/bitwise op:
/// `op`: `0=Add, 1=Sub, 2=Mul, 3=Div, 4=Mod, 5=BitAnd, 6=BitOr, 7=BitXor, 8=Shl, 9=Shr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_binop(
    worker: *mut OSWorker,
    op: u32,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let a = bigint_to_i128(Value::from_parts(lhs_hdr, lhs_pay));
    let b = bigint_to_i128(Value::from_parts(rhs_hdr, rhs_pay));
    let res = match op {
        0 => a.wrapping_add(b),
        1 => a.wrapping_sub(b),
        2 => a.wrapping_mul(b),
        3 => {
            if b == 0 {
                let msg = b"DivisionByZero";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            a.wrapping_div(b)
        }
        4 => {
            if b == 0 {
                let msg = b"DivisionByZero";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            a.wrapping_rem(b)
        }
        5 => a & b,
        6 => a | b,
        7 => a ^ b,
        8 => {
            if b < 0 {
                let msg = b"NegativeBitShift";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let sh = (b as u32).min(127);
            a.wrapping_shl(sh)
        }
        9 => {
            if b < 0 {
                let msg = b"NegativeBitShift";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let sh = (b as u32).min(127);
            a.wrapping_shr(sh)
        }
        _ => 0,
    };
    let val = w.alloc_bigint_i128(res);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Compares two `Bigint` values, returning `-1` (`lhs < rhs`), `0` (`==`), or `1` (`>`).
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_bigint_cmp(
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
) -> i64 {
    let a = bigint_to_i128(Value::from_parts(lhs_hdr, lhs_pay));
    let b = bigint_to_i128(Value::from_parts(rhs_hdr, rhs_pay));
    match a.cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// Negates a `Bigint` value (`-x`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_neg(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let v = bigint_to_i128(Value::from_parts(hdr, pay)).wrapping_neg();
    let res = w.alloc_bigint_i128(v);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Computes absolute value of a `Bigint` (`x.abs()`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_abs(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let v = bigint_to_i128(Value::from_parts(hdr, pay)).wrapping_abs();
    let res = w.alloc_bigint_i128(v);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Converts a `Bigint` to `int` (`i64`), throwing if outside `i64` range.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_to_int(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
) -> i64 {
    let w = unsafe { &mut *worker };
    let v = bigint_to_i128(Value::from_parts(hdr, pay));
    if let Ok(n) = i64::try_from(v) {
        n
    } else {
        w.throw_message("Bigint.to_int: value out of int range");
        0
    }
}

// ============================================================================
// Uint8Array (`BytesObject`) & UTF-8 String Conversion Helpers
// ============================================================================

/// Allocates a non-moving [`BytesObject`] copying `len` bytes from `ptr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_from_raw(
    worker: *mut OSWorker,
    ptr: *const u8,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let data = if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    let res = w.alloc_bytes(data);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Allocates a zero-filled non-moving [`BytesObject`] of `size` bytes (`uint8array.zeroes`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_zeroes(worker: *mut OSWorker, size: i64, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let Ok(n) = usize::try_from(size) else {
        w.throw_message("uint8array.zeroes: negative size");
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let arc: Arc<[u8]> = Arc::from(vec![0u8; n].into_boxed_slice());
    let res = w.alloc_bytes_from_arc(arc);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Concatenates two [`BytesObject`]s (`a.concat(b)`), returning a new non-moving [`BytesObject`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_concat(
    worker: *mut OSWorker,
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let a = Value::from_parts(a_hdr, a_pay);
    let b = Value::from_parts(b_hdr, b_pay);
    let sa = unsafe { read_bytes_slice(a).unwrap_or(&[]) };
    let sb = unsafe { read_bytes_slice(b).unwrap_or(&[]) };
    let mut buf = Vec::with_capacity(sa.len().saturating_add(sb.len()));
    buf.extend_from_slice(sa);
    buf.extend_from_slice(sb);
    let arc: Arc<[u8]> = Arc::from(buf.into_boxed_slice());
    let res = w.alloc_bytes_from_arc(arc);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Clamps a signed slice index against `len` (Python/JS/BAML negative-index semantics).
#[inline]
fn clamp_slice_index(idx: i64, len: usize) -> usize {
    let len_i128 = len as i128;
    let resolved = if idx < 0 {
        len_i128 + i128::from(idx)
    } else {
        i128::from(idx)
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        resolved.clamp(0, len_i128) as usize
    }
}

/// Returns a newly allocated [`BytesObject`] containing bytes `[start, end)` (`b.slice(start, end)`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_slice(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = Value::from_parts(hdr, pay);
    let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
    let lo = clamp_slice_index(start, bytes.len());
    let hi = clamp_slice_index(end, bytes.len());
    let slice = if lo < hi { &bytes[lo..hi] } else { &[] };
    let arc: Arc<[u8]> = Arc::from(slice);
    let res = w.alloc_bytes_from_arc(arc);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Converts a BAML `string` (`STRING | STRING_SLICE | EXTERNAL_STRING`) into a [`BytesObject`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_to_utf8(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = Value::from_parts(hdr, pay);
    // Copy into Arc<[u8]> BEFORE allocating the BytesObject shell so GC cannot move `val`.
    let arc: Arc<[u8]> = Arc::from(unsafe { read_string_bytes(val).unwrap_or(&[]) });
    let res = w.alloc_bytes_from_arc(arc);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Decodes a [`BytesObject`] into a BAML `string`, throwing if the bytes are not valid UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_from_utf8(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = Value::from_parts(hdr, pay);
    let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
    if std::str::from_utf8(bytes).is_err() {
        w.throw_message("string.from_utf8: invalid UTF-8 sequence");
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    }
    let res = if bytes.len() >= EXTERNAL_STRING_THRESHOLD {
        // Clone the Arc<[u8]> (or copy if len==0) BEFORE allocating the ExternalStringObject shell.
        let arc: Arc<[u8]> = Arc::from(bytes);
        w.alloc_external_string_from_arc(arc)
    } else {
        // Copy small byte slice to an owned stack/heap buffer before GC-triggering allocation.
        let owned = bytes.to_vec();
        w.alloc_inline_string(&owned)
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Lossily decodes a [`BytesObject`] into a BAML `string` (`Uint8Array.to_string`),
/// replacing each invalid UTF-8 sequence with U+FFFD (`\u{FFFD}`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_to_string_lossy(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = Value::from_parts(hdr, pay);
    let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
    let decoded = String::from_utf8_lossy(bytes).into_owned();
    let res = w.alloc_string(&decoded);
    if !out.is_null() {
        unsafe { *out = res };
    }
}
