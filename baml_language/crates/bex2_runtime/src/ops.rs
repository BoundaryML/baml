//! Core runtime operations and cross-platform C-ABI helpers for Cranelift-compiled BAML code:
//! - Strings (`SmolStringObject`, `StringObject`, `StringSliceObject`).
//! - Wait-free `ArrayObject` reads + lock-serialized writes with optimistic pre-allocation.
//! - Epoch seqlock `MapObject` reads (inline linear scan `<= 8`, open-addressed index `> 8`)
//!   + lock-serialized writes with optimistic pre-allocation.
//! - Non-moving `ThinArc<[u8]>` `BytesObject` (`uint8array`).
//! - Arbitrary-precision two's-complement `BigIntObject`.
//! - Structural equality, runtime type tests (`RealizedTy<TypeHead>`), open-world virtual
//!   dispatch (`InterfaceObject` / `ImplRuleObject`), exceptions, and core I/O.

use std::{
    ffi::c_void,
    io::Write,
    ptr::{self, NonNull},
    sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering, fence},
};

use baml_heap2_types::{
    ArrayObject, ArrayStorageObject, BigIntObject, BytesObject, ClassObject, EnumObject,
    EnumVariantObject, ImplRuleObject, InstanceObject, InterfaceObject, MapEntriesObject,
    MapIndexObject, MapObject, ObjectHeaderFlags, RustInstanceObject, SmolStringObject,
    StringObject, StringSliceObject, ThinArc, ThinPtr, TrampolineFn, TupleObject, TypeHead,
    TypeObject, Value, atomic_load_u128_relaxed, atomic_load_value_relaxed, atomic_store_u128_pub,
    fnv1a_32, tag, try_lock_object, unlock_object,
};
use baml_type::{Literal, RealizedTy, TyTemplate};
use bex2_heap::OSWorker;
use num_bigint::{BigInt, Sign};

/// Maximum structural recursion depth for equality, formatting, and hashing (cycle guard).
pub const MAX_RECURSION_DEPTH: usize = 128;

/// Maximum entry capacity for small-map linear-scan mode (`index == None`).
const SMALL_MAP_MAX_CAP: usize = 8;

/// Empty slot sentinel in `MapIndexObject::slots`.
const MAP_SLOT_EMPTY: u64 = 0;

/// Tombstone slot sentinel in `MapIndexObject::slots`.
const MAP_SLOT_TOMBSTONE: u64 = u64::MAX;

#[inline]
const fn pack_map_slot(hash: u32, record_idx: u32) -> u64 {
    debug_assert!(hash != 0);
    (hash as u64) | (((record_idx as u64) + 1) << 32)
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
const fn unpack_map_slot(slot: u64) -> (u32, usize) {
    let hash = slot as u32;
    let rec_idx = ((slot >> 32) as usize) - 1;
    (hash, rec_idx)
}

// ============================================================================
// Safepoint-Aware Container Lock Helpers (ObjectHeaderFlags::LOCKED)
// ============================================================================

/// Acquires `ObjectHeaderFlags::LOCKED` on the rooted container at `root_idx`
/// using TTAS backoff, polling safepoints under contention (reloading the
/// possibly GC-relocated root address on each retry).
///
/// INVARIANT: Never allocate, trigger GC, or invoke BAML callbacks while holding the lock.
#[inline]
unsafe fn lock_container_rooted<T>(worker: &mut OSWorker, root_idx: usize) -> *mut T {
    let mut spins: u32 = 0;
    loop {
        let obj = worker.get_root(root_idx).as_ptr_unchecked();
        if unsafe { try_lock_object(obj) } {
            // Order the `LOCKED` store strictly before all subsequent writer
            // mutations on weakly-ordered architectures (e.g. ARM64) so seqlock
            // readers never observe mutated fields while reading `LOCKED == 0`.
            fence(Ordering::SeqCst);
            return obj.cast::<T>();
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

/// Releases `ObjectHeaderFlags::LOCKED` on `obj`.
#[inline]
unsafe fn unlock_container<T>(obj: *mut T) {
    unsafe { unlock_object(obj.cast::<u8>()) };
}

/// Increments `MapObject::epoch` (`Release`) and releases `ObjectHeaderFlags::LOCKED`.
#[inline]
unsafe fn unlock_map_bump_version(map: *mut MapObject) {
    unsafe {
        (*map).epoch.fetch_add(1, Ordering::Release);
        unlock_object(map.cast::<u8>());
    }
}

/// Wait-free snapshot of `(len, storage)` from `ArrayObject` using ONE 128-bit
/// relaxed load + Acquire fence (0 locks, 0 atomic writes).
#[inline]
pub(crate) unsafe fn snapshot_array_len_and_storage(
    arr: *const ArrayObject,
) -> (usize, Option<ThinPtr<ArrayStorageObject>>) {
    unsafe { bex2_scheduler::snapshot_array_len_and_storage(arr) }
}

/// Publishes `(len, storage)` to a locked `ArrayObject` in ONE 128-bit
/// publication-safe store.
#[inline]
unsafe fn publish_array_len_and_storage(
    arr: *mut ArrayObject,
    len: usize,
    storage: Option<ThinPtr<ArrayStorageObject>>,
) {
    let addr = storage.map_or(0u64, |p| p.addr().as_ptr() as u64);
    let packed = u128::from(len as u64) | (u128::from(addr) << 64);
    unsafe {
        atomic_store_u128_pub((&raw mut (*arr).len).cast::<u128>(), packed);
    }
}

/// Atomically snapshots `(entries, index)` from `MapObject` in ONE 128-bit load + Acquire fence.
#[inline]
#[allow(clippy::cast_possible_truncation)]
unsafe fn snapshot_map_backing(
    map: *const MapObject,
) -> (
    Option<ThinPtr<MapEntriesObject>>,
    Option<ThinPtr<MapIndexObject>>,
) {
    let packed = unsafe { atomic_load_u128_relaxed((&raw const (*map).entries).cast::<u128>()) };
    fence(Ordering::Acquire);
    let entries_addr = packed as u64 as usize;
    let index_addr = (packed >> 64) as u64 as usize;
    let entries = NonNull::new(entries_addr as *mut ()).map(|nn| unsafe { ThinPtr::from_addr(nn) });
    let index = NonNull::new(index_addr as *mut ()).map(|nn| unsafe { ThinPtr::from_addr(nn) });
    (entries, index)
}

/// Atomically publishes `(entries, index)` to a locked `MapObject` in ONE 128-bit store.
#[inline]
unsafe fn publish_map_backing(
    map: *mut MapObject,
    entries: Option<ThinPtr<MapEntriesObject>>,
    index: Option<ThinPtr<MapIndexObject>>,
) {
    let e_addr = entries.map_or(0u64, |p| p.addr().as_ptr() as u64);
    let i_addr = index.map_or(0u64, |p| p.addr().as_ptr() as u64);
    let packed = u128::from(e_addr) | (u128::from(i_addr) << 64);
    unsafe {
        atomic_store_u128_pub((&raw mut (*map).entries).cast::<u128>(), packed);
    }
}

/// Reads a `BytesObject`'s byte slice (`&[]` when empty).
#[inline]
pub unsafe fn read_bytes_slice<'a>(val: Value) -> Option<&'a [u8]> {
    if val.type_id() != tag::BYTES {
        return None;
    }
    let ptr = val.as_ptr_unchecked();
    if ptr.is_null() {
        return Some(&[]);
    }
    let b = unsafe { &*ptr.cast::<BytesObject>() };
    Some(b.as_slice())
}

// ============================================================================
// String helpers (`SMOL_STRING`, `STRING`, `STRING_SLICE`)
// ============================================================================

/// Reads a `SMOL_STRING`, `STRING`, or `STRING_SLICE` value's UTF-8 byte slice.
#[inline]
pub unsafe fn read_string_bytes<'a>(val: Value) -> Option<&'a [u8]> {
    unsafe { bex2_heap::read_string_bytes(val) }
}

/// Reads a `SMOL_STRING`, `STRING`, or `STRING_SLICE` value as `&str`.
#[inline]
pub unsafe fn read_str<'a>(val: Value) -> Option<&'a str> {
    unsafe { bex2_heap::read_string_str(val) }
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

/// Returns the non-zero 32-bit FNV-1a hash of a string `Value`, caching in
/// `StringHash` for `StringObject` and `StringSliceObject`.
#[inline]
pub unsafe fn string_hash_u32(val: Value) -> u32 {
    let ptr = val.as_ptr_unchecked();
    if ptr.is_null() {
        return fnv1a_32(&[]);
    }
    match val.type_id() {
        tag::SMOL_STRING => {
            let s = unsafe { &*ptr.cast::<SmolStringObject>() };
            fnv1a_32(s.as_bytes())
        }
        tag::STRING => {
            let s = unsafe { &*ptr.cast::<StringObject>() };
            let cached = s.hash.get();
            if cached != 0 {
                cached
            } else {
                let h = fnv1a_32(s.as_str().as_bytes());
                s.hash.set(h);
                h
            }
        }
        tag::STRING_SLICE => {
            let s = unsafe { &*ptr.cast::<StringSliceObject>() };
            let cached = s.hash.get();
            if cached != 0 {
                cached
            } else {
                let h = fnv1a_32(s.as_str().as_bytes());
                s.hash.set(h);
                h
            }
        }
        _ => fnv1a_32(&[]),
    }
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
const fn fold_hash_u32(h: u64) -> u32 {
    let folded = (h as u32) ^ ((h >> 32) as u32);
    if folded == 0 { 1 } else { folded }
}

/// Computes a GC-stable non-zero 32-bit structural hash for a map key [`Value`].
///
/// Never hashes transient heap addresses: returns `Err` for unhashable object types
/// (instances, arrays, maps, closures, futures, etc.).
pub unsafe fn hash_value(worker: &OSWorker, val: Value) -> Result<u32, String> {
    let _ = worker;
    unsafe { hash_value_depth(val, 0) }
}

unsafe fn hash_value_depth(val: Value, depth: usize) -> Result<u32, String> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err("TypeError: maximum recursion depth exceeded while hashing key".to_string());
    }
    match val.type_id() {
        tag::NULL => Ok(fold_hash_u32(0x517c_c1b7_2722_0a95)),
        tag::BOOL => Ok(fold_hash_u32(if val.raw_payload() != 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            0xbf58_476d_1ce4_e5b9
        })),
        tag::INT => Ok(fold_hash_u32(splitmix64(val.raw_payload()))),
        tag::FLOAT => {
            let f = f64::from_bits(val.raw_payload());
            let canonical = if f == 0.0 {
                0.0f64.to_bits()
            } else if f.is_nan() {
                f64::NAN.to_bits()
            } else {
                f.to_bits()
            };
            Ok(fold_hash_u32(splitmix64(canonical)))
        }
        tag::SMOL_STRING | tag::STRING | tag::STRING_SLICE => Ok(unsafe { string_hash_u32(val) }),
        tag::BIGINT => {
            let raw = val.as_ptr_unchecked();
            if raw.is_null() {
                return Ok(fold_hash_u32(splitmix64(0)));
            }
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            #[allow(clippy::cast_possible_truncation)]
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs =
                unsafe { std::slice::from_raw_parts(BigIntObject::limbs_ptr_raw(raw), count) };
            let mut acc: u64 = 0x243f_6a88_85a3_08d3 ^ (count as u64);
            for &limb in limbs {
                acc = splitmix64(acc.rotate_left(17) ^ limb);
            }
            Ok(fold_hash_u32(acc))
        }
        tag::ENUM_VARIANT => {
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            let disc = u64::from(unsafe { (*ev).index });
            let tag_raw = unsafe { (*ev).type_tag.raw() };
            let owner_hash = if tag_raw != 0 {
                tag_raw
            } else {
                let owner_name = unsafe { (*ev).owner.as_ref().name() };
                u64::from(fnv1a_32(owner_name.as_bytes()))
            };
            Ok(fold_hash_u32(splitmix64(disc ^ owner_hash.rotate_left(17))))
        }
        tag::BYTES => {
            let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
            Ok(fold_hash_u32(splitmix64(
                u64::from(fnv1a_32(bytes)) ^ (bytes.len() as u64),
            )))
        }
        tag::TUPLE => {
            let raw = val.as_ptr_unchecked();
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let slots = unsafe { TupleObject::data_ptr_raw(raw) };
            let mut acc: u64 = 0x9e37_79b9_7f4a_7c15 ^ (len as u64);
            for i in 0..len {
                let elem = unsafe { atomic_load_value_relaxed(&raw const (*slots.add(i)).value) };
                let eh = u64::from(unsafe { hash_value_depth(elem, depth + 1)? });
                acc = splitmix64(acc.rotate_left(13) ^ eh);
            }
            Ok(fold_hash_u32(acc))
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

/// Concatenates two BAML strings into a newly allocated `SmolStringObject` (<= 29B)
/// or `StringObject` (> 29B).
pub unsafe fn string_concat(w: &mut OSWorker, a: Value, b: Value) -> Value {
    let sa = unsafe { read_str(a).unwrap_or("") };
    let sb = unsafe { read_str(b).unwrap_or("") };
    let total = sa
        .len()
        .checked_add(sb.len())
        .expect("string length overflow");
    if total <= SmolStringObject::MAX_LEN {
        let mut buf = [0u8; SmolStringObject::MAX_LEN];
        buf[..sa.len()].copy_from_slice(sa.as_bytes());
        buf[sa.len()..total].copy_from_slice(sb.as_bytes());
        let combined = std::str::from_utf8(&buf[..total]).unwrap_or("");
        return w.alloc_string(combined);
    }
    let mut combined = String::with_capacity(total);
    combined.push_str(sa);
    combined.push_str(sb);
    w.alloc_string(&combined)
}

/// Returns the UTF-8 character count of a BAML string.
pub unsafe fn string_len(val: Value) -> i64 {
    let ptr = val.as_ptr_unchecked();
    if ptr.is_null() {
        return 0;
    }
    #[allow(clippy::cast_possible_wrap)]
    match val.type_id() {
        tag::SMOL_STRING => {
            let s = unsafe { &*ptr.cast::<SmolStringObject>() };
            s.as_str().chars().count() as i64
        }
        tag::STRING => {
            let s = unsafe { &*ptr.cast::<StringObject>() };
            s.char_len as i64
        }
        tag::STRING_SLICE => {
            let s = unsafe { &*ptr.cast::<StringSliceObject>() };
            i64::from(s.char_len)
        }
        _ => 0,
    }
}

/// Returns the UTF-8 byte length of a BAML string.
pub unsafe fn string_byte_len(val: Value) -> i64 {
    let ptr = val.as_ptr_unchecked();
    if ptr.is_null() {
        return 0;
    }
    #[allow(clippy::cast_possible_wrap)]
    match val.type_id() {
        tag::SMOL_STRING => {
            let s = unsafe { &*ptr.cast::<SmolStringObject>() };
            i64::from(s.len)
        }
        tag::STRING => {
            let s = unsafe { &*ptr.cast::<StringObject>() };
            s.byte_len as i64
        }
        tag::STRING_SLICE => {
            let s = unsafe { &*ptr.cast::<StringSliceObject>() };
            i64::from(s.byte_len)
        }
        _ => 0,
    }
}

/// Slices a BAML string by UTF-8 character indices `[start, end)`.
///
/// Allocates a `SmolStringObject` for slices `<= 29` bytes, or a `StringSliceObject`
/// sharing the parent's `SharedStr` otherwise.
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
    let char_len = c_end - c_start;

    let byte_start = s
        .char_indices()
        .nth(c_start)
        .map_or(s.len(), |(idx, _)| idx);
    let byte_end = s.char_indices().nth(c_end).map_or(s.len(), |(idx, _)| idx);
    let byte_len = byte_end - byte_start;

    if byte_len <= SmolStringObject::MAX_LEN {
        let mut buf = [0u8; SmolStringObject::MAX_LEN];
        buf[..byte_len].copy_from_slice(&s.as_bytes()[byte_start..byte_end]);
        let sub = std::str::from_utf8(&buf[..byte_len]).unwrap_or("");
        return w.alloc_string(sub);
    }

    match val.type_id() {
        tag::STRING => {
            let p = val.as_ptr_unchecked().cast::<StringObject>();
            if let Some(shared) = unsafe { (*p).text.clone() }
                && let (Ok(off_u32), Ok(len_u32), Ok(char_u32)) = (
                    u32::try_from(byte_start),
                    u32::try_from(byte_len),
                    u32::try_from(char_len),
                )
            {
                return w.alloc_string_slice(shared, off_u32, len_u32, char_u32);
            }
            let owned = s[byte_start..byte_end].to_owned();
            w.alloc_string(&owned)
        }
        tag::STRING_SLICE => {
            let p = val.as_ptr_unchecked().cast::<StringSliceObject>();
            let base_off = unsafe { (*p).offset as usize };
            let abs_start = base_off.saturating_add(byte_start);
            if let Some(shared) = unsafe { (*p).text.clone() }
                && let (Ok(off_u32), Ok(len_u32), Ok(char_u32)) = (
                    u32::try_from(abs_start),
                    u32::try_from(byte_len),
                    u32::try_from(char_len),
                )
            {
                return w.alloc_string_slice(shared, off_u32, len_u32, char_u32);
            }
            let owned = s[byte_start..byte_end].to_owned();
            w.alloc_string(&owned)
        }
        _ => {
            let owned = s[byte_start..byte_end].to_owned();
            w.alloc_string(&owned)
        }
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
/// custom `hooks.to_string` when defined. Returns `None` if a custom `to_string`
/// hook threw an exception on `worker`. Guarded against cyclic object graphs.
pub unsafe fn format_value_to_string(worker: &mut OSWorker, val: Value) -> Option<String> {
    unsafe { format_value_depth(worker, val, 0, false) }
}

/// Formats a [`Value`] structurally, skipping any top-level custom `to_string`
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
        tag::BOOL => Some(if val.raw_payload() != 0 {
            "true".to_string()
        } else {
            "false".to_string()
        }),
        tag::INT => Some(val.as_int().unwrap_or(0).to_string()),
        tag::FLOAT => Some(format_float(val.as_float().unwrap_or(0.0))),
        tag::BIGINT => Some(unsafe { bigint_to_num(val) }.to_string()),
        tag::SMOL_STRING | tag::STRING | tag::STRING_SLICE => {
            Some(unsafe { read_str(val).unwrap_or("") }.to_string())
        }
        tag::ENUM_VARIANT => {
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            Some(unsafe { &*(*ev).name }.to_string())
        }
        tag::RUST_INSTANCE => {
            let raw = val.as_ptr_unchecked();
            let inst = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let inst_ref = unsafe { inst.as_ref() };
            if inst_ref.type_tag().raw() == 0 {
                Some("<rust_instance>".to_string())
            } else {
                let cls_ref = unsafe { inst_ref.class().as_ref() };
                Some(format!("{} {{ <rust> }}", cls_ref.name()))
            }
        }
        tag::INSTANCE => {
            let mark = worker.root_mark();
            let r_inst = worker.push_root(val);
            let raw = val.as_ptr_unchecked();
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let class_ptr = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { class_ptr.as_ref() };

            if !skip_top_hook && let Some(to_str_fn) = cls_ref.hooks().to_string {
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

            let class_name = cls_ref.name().to_string();
            let type_args = usize::from(*cls_ref.type_args());
            let fields = cls_ref.fields();
            let field_count = fields.len();

            let mut buf = String::new();
            buf.push_str(&class_name);
            buf.push_str(" {");
            for (i, field) in fields.iter().enumerate() {
                if i > 0 {
                    buf.push_str(", ");
                } else {
                    buf.push(' ');
                }
                buf.push_str(&field.name);
                buf.push_str(": ");
                let cur_raw = worker.get_root(r_inst).as_ptr_unchecked();
                let field_val = unsafe {
                    (*InstanceObject::slots_ptr_raw(cur_raw).add(type_args + i)).get_relaxed()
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
                let Some(st) = storage else {
                    break;
                };
                if i >= cur_len {
                    break;
                }
                if i > 0 {
                    buf.push_str(", ");
                }
                let data =
                    unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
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
            let (entries_opt, _) = unsafe { snapshot_map_backing(cur_map) };
            let used = unsafe {
                (&*(&raw const (*cur_map).used).cast::<AtomicU32>()).load(Ordering::Acquire)
            } as usize;
            if let Some(entries_ptr) = entries_opt
                && used > 0
            {
                #[allow(clippy::cast_possible_truncation)]
                let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
                let limit = used.min(cap);
                let r_entries = worker.push_root(Value::from_ptr(
                    tag::MAP_ENTRIES,
                    entries_ptr.addr().as_ptr().cast::<u8>(),
                ));
                for i in 0..limit {
                    let cur_entries_raw = worker.get_root(r_entries).as_ptr_unchecked();
                    let cur_entries = unsafe {
                        ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                            cur_entries_raw.cast(),
                        ))
                    };
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { *cur_entries.as_ref().capacity() } as usize;
                    if i >= cur_cap {
                        break;
                    }
                    let hashes =
                        unsafe { MapEntriesObject::hashes_ptr_raw(cur_entries_raw, cur_cap) };
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec =
                        unsafe { &*MapEntriesObject::records_ptr_raw(cur_entries_raw).add(i) };
                    let entry_key = rec.key.get_relaxed();
                    let entry_val = rec.value.get_relaxed();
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
            let raw = val.as_ptr_unchecked();
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let mut buf = String::from("(");
            for i in 0..len {
                if i > 0 {
                    buf.push_str(", ");
                }
                let cur_raw = worker.get_root(r_tup).as_ptr_unchecked();
                let slots = unsafe { TupleObject::data_ptr_raw(cur_raw) };
                let elem = unsafe { atomic_load_value_relaxed(&raw const (*slots.add(i)).value) };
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
            let len =
                unsafe { (&*(&raw const (*obj).len).cast::<AtomicU64>()).load(Ordering::Acquire) };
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
/// - `ArrayObject`: ONE 128-bit `atomic_load_u128_relaxed` snapshotting `(len, ptr)`,
///   bounds check, and ONE relaxed `SharedValue` load on `storage.data[idx]`.
/// - `BytesObject`: bounds check (supporting negative indices) and atomic byte read,
///   returning `Value::int(byte)`.
pub unsafe fn array_get(w: &mut OSWorker, arr: Value, index: i64) -> Value {
    if arr.type_id() == tag::BYTES {
        let obj = unsafe { &*arr.as_ptr_unchecked().cast::<BytesObject>() };
        let slice = obj.as_slice();
        let len = slice.len();
        let Some(idx) = resolve_array_index(len, index) else {
            throw_panic_message(
                w,
                &format!("IndexOutOfBounds: index {index} out of range for length {len}"),
            );
            return Value::NULL;
        };
        let byte =
            unsafe { (&*slice.as_ptr().add(idx).cast::<AtomicU8>()).load(Ordering::Acquire) };
        return Value::int(i64::from(byte));
    }
    if arr.type_id() != tag::ARRAY {
        throw_panic_message(w, "IndexOutOfBounds: expected array");
        return Value::NULL;
    }
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(obj) };
    let Some(idx) = resolve_array_index(len, index) else {
        throw_panic_message(
            w,
            &format!("IndexOutOfBounds: index {index} out of range for length {len}"),
        );
        return Value::NULL;
    };
    let Some(st) = storage else {
        throw_panic_message(w, "IndexOutOfBounds: null array storage");
        return Value::NULL;
    };
    let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
    unsafe { (*data.add(idx)).get_relaxed() }
}

/// Lock-serialized bounds-checked array (or `uint8array`) write (never allocates/throws
/// while holding `LOCKED`). For `uint8array`, masks `val` to the low 8 bits (`& 0xff`).
pub unsafe fn array_set(w: &mut OSWorker, arr: Value, index: i64, val: Value) {
    if arr.type_id() == tag::BYTES {
        if val.type_id() != tag::INT {
            w.throw_message("TypeError: uint8array index assignment requires int");
            return;
        }
        #[allow(clippy::cast_possible_truncation)]
        let byte = (val.raw_payload() & 0xff) as u8;
        let mark = w.root_mark();
        let r_arr = w.push_root(arr);

        let obj = unsafe { lock_container_rooted::<BytesObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let len = unsafe { (*obj).len as usize };
        let resolved = resolve_array_index(len, index);
        if let Some(idx) = resolved {
            let mut old_arc: Option<ThinArc<[u8]>> = None;
            let obj_mut = unsafe { &mut *obj };
            if let Some(unique_slice) = obj_mut.as_mut_slice_unique() {
                unsafe {
                    (&*unique_slice.as_ptr().add(idx).cast::<AtomicU8>())
                        .store(byte, Ordering::Release);
                }
            } else {
                // Copy-on-write if the backing `ThinArc<[u8]>` is shared.
                let mut owned = obj_mut.as_slice().to_vec();
                owned[idx] = byte;
                let new_arc = ThinArc::<[u8]>::from(owned.as_slice());
                old_arc = obj_mut.text.replace(new_arc);
            }
            unsafe { unlock_container(obj) };
            drop(old_arc);
            w.pop_roots_to(mark);
            return;
        }

        // Release LOCKED BEFORE allocating exception string!
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        throw_panic_message(
            w,
            &format!("IndexOutOfBounds: index {index} out of range for length {len}"),
        );
        return;
    }
    if arr.type_id() != tag::ARRAY {
        throw_panic_message(w, "IndexOutOfBounds: expected array");
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_val = w.push_root(val);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let storage = unsafe { (*obj).ptr };
    let resolved = resolve_array_index(len, index);
    if let Some(idx) = resolved
        && let Some(st) = storage
    {
        let cur_val = w.get_root(r_val);
        let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
        unsafe {
            (*data.add(idx)).store_pub(cur_val);
            unlock_container(obj);
        }
        w.pop_roots_to(mark);
        return;
    }

    // Release LOCKED BEFORE allocating exception string!
    unsafe { unlock_container(obj) };
    w.pop_roots_to(mark);
    if resolved.is_none() {
        throw_panic_message(
            w,
            &format!("IndexOutOfBounds: index {index} out of range for length {len}"),
        );
    } else {
        throw_panic_message(w, "IndexOutOfBounds: null array storage");
    }
}

/// Lock-serialized append to `arr` with optimistic pre-allocation on growth:
/// NEVER allocates or triggers GC while holding `LOCKED`, and publishes
/// `(new_len, ptr)` atomically via ONE 128-bit `atomic_store_u128_pub`.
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
        #[allow(clippy::cast_possible_truncation)]
        let len = unsafe { (*obj).len as usize };
        let storage = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cap = storage.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        // Fast path: fits in existing storage.
        if len < cap
            && let Some(st) = storage
        {
            let v = w.get_root(r_val);
            let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                (*data.add(len)).store_pub(v);
                publish_array_len_and_storage(obj, len + 1, Some(st));
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        // Growth needed: release LOCKED BEFORE allocating new ArrayStorageObject!
        let desired_cap = if cap == 0 { 4 } else { cap.saturating_mul(2) };
        unsafe { unlock_container(obj) };

        let new_storage = w.alloc_array_storage(desired_cap);
        let r_new_storage = w.push_root(Value::from_ptr(
            tag::ARRAY_STORAGE,
            new_storage.addr().as_ptr().cast::<u8>(),
        ));

        // Re-acquire LOCKED on possibly GC-relocated ArrayObject.
        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let cur_len = unsafe { (*obj).len as usize };
        let cur_storage = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cur_cap = cur_storage.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        if cur_len < cur_cap
            && let Some(st) = cur_storage
        {
            // Another writer already grew the array; push into existing storage directly.
            let v = w.get_root(r_val);
            let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                (*data.add(cur_len)).store_pub(v);
                publish_array_len_and_storage(obj, cur_len + 1, Some(st));
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        if cur_len < desired_cap {
            // Install our pre-allocated storage, copy elements, and publish atomically.
            let prealloc_raw = w.get_root(r_new_storage).as_ptr_unchecked();
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            let v = w.get_root(r_val);
            unsafe {
                let dst = ArrayStorageObject::data_ptr_raw(prealloc_raw);
                if let Some(src_st) = cur_storage
                    && cur_len > 0
                {
                    let src = ArrayStorageObject::data_ptr_raw(src_st.addr().as_ptr().cast::<u8>());
                    for i in 0..cur_len {
                        (*dst.add(i)).store_pub((*src.add(i)).get_relaxed());
                    }
                }
                (*dst.add(cur_len)).store_pub(v);
                publish_array_len_and_storage(obj, cur_len + 1, Some(prealloc));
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
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let storage = unsafe { (*obj).ptr };
    let Some(st) = storage else {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    };
    if len == 0 {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    }

    let val = unsafe {
        let new_len = len - 1;
        let data = ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>());
        let popped = (*data.add(new_len)).get_relaxed();
        // Shrink visible length atomically without overwriting `data[new_len]`:
        // concurrent wait-free `array_get` readers holding an older `(len, ptr)`
        // snapshot continue reading valid values, while Stop-The-World GC
        // clears dead tail slots `storage.data[arr.len..storage.capacity]` to `Value::NULL`.
        publish_array_len_and_storage(obj, new_len, Some(st));
        unlock_container(obj);
        popped
    };
    w.pop_roots_to(mark);
    val
}

/// Lock-serialized clear of `arr` (`len = 0`), leaving dead tail slots to be
/// cleared by Stop-The-World GC so concurrent wait-free readers remain safe.
pub unsafe fn array_clear(w: &mut OSWorker, arr: Value) {
    if arr.type_id() != tag::ARRAY {
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    let storage = unsafe { (*obj).ptr };
    unsafe {
        publish_array_len_and_storage(obj, 0, storage);
        unlock_container(obj);
    }
    w.pop_roots_to(mark);
}

/// Returns a new array containing elements `[start, end)` of `arr`.
pub unsafe fn array_slice(w: &mut OSWorker, arr: Value, start: i64, end: i64) -> Value {
    if arr.type_id() != tag::ARRAY {
        return w.alloc_array(0, None);
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
    let elem_ty = unsafe { (*obj).ty };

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
        if actual_len > 0
            && let Some(src_st) = src_storage
            && let Some(dst_st) = unsafe { (*dst_arr).ptr }
        {
            unsafe {
                let src =
                    ArrayStorageObject::data_ptr_raw(src_st.addr().as_ptr().cast::<u8>()).add(s);
                let dst = ArrayStorageObject::data_ptr_raw(dst_st.addr().as_ptr().cast::<u8>());
                for i in 0..actual_len {
                    (*dst.add(i)).store_pub((*src.add(i)).get_relaxed());
                }
                publish_array_len_and_storage(dst_arr, actual_len, Some(dst_st));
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
        let Some(st) = storage else {
            break;
        };
        if i >= cur_len {
            break;
        }
        if i > 0 {
            out.push_str(&sep_str);
        }
        let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
        let elem = unsafe { (*data.add(i)).get_relaxed() };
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
        return w.alloc_array(0, None);
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let obj = arr.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
    let elem_ty = unsafe { (*obj).ty };

    let out = w.alloc_array(len, elem_ty);
    if len > 0 {
        let src_arr = w.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
        let dst_arr = out.as_ptr_unchecked().cast::<ArrayObject>();
        let (cur_len, src_storage) = unsafe { snapshot_array_len_and_storage(src_arr) };
        let copy_len = cur_len.min(len);
        if copy_len > 0
            && let Some(src_st) = src_storage
            && let Some(dst_st) = unsafe { (*dst_arr).ptr }
        {
            unsafe {
                let src = ArrayStorageObject::data_ptr_raw(src_st.addr().as_ptr().cast::<u8>());
                let dst = ArrayStorageObject::data_ptr_raw(dst_st.addr().as_ptr().cast::<u8>());
                for i in 0..copy_len {
                    (*dst.add(i)).store_pub((*src.add(copy_len - 1 - i)).get_relaxed());
                }
                publish_array_len_and_storage(dst_arr, copy_len, Some(dst_st));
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
        (l, unsafe { (*obj).ty })
    } else {
        (0, None)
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
        if let Some(dst_st) = unsafe { (*dst_arr).ptr } {
            unsafe {
                let dst = ArrayStorageObject::data_ptr_raw(dst_st.addr().as_ptr().cast::<u8>());
                let mut written = 0usize;
                if len_a > 0 {
                    let src_a = w.get_root(ra).as_ptr_unchecked().cast::<ArrayObject>();
                    let (cur_a, storage_a) = snapshot_array_len_and_storage(src_a);
                    let n_a = cur_a.min(len_a);
                    if n_a > 0
                        && let Some(st_a) = storage_a
                    {
                        let src =
                            ArrayStorageObject::data_ptr_raw(st_a.addr().as_ptr().cast::<u8>());
                        for i in 0..n_a {
                            (*dst.add(written)).store_pub((*src.add(i)).get_relaxed());
                            written += 1;
                        }
                    }
                }
                if len_b > 0 {
                    let src_b = w.get_root(rb).as_ptr_unchecked().cast::<ArrayObject>();
                    let (cur_b, storage_b) = snapshot_array_len_and_storage(src_b);
                    let n_b = cur_b.min(len_b);
                    if n_b > 0
                        && let Some(st_b) = storage_b
                    {
                        let src =
                            ArrayStorageObject::data_ptr_raw(st_b.addr().as_ptr().cast::<u8>());
                        for i in 0..n_b {
                            (*dst.add(written)).store_pub((*src.add(i)).get_relaxed());
                            written += 1;
                        }
                    }
                }
                publish_array_len_and_storage(dst_arr, written, Some(dst_st));
            }
        }
    }

    w.pop_roots_to(mark);
    out
}

// ============================================================================
// Map operations (Epoch Seqlock Reads + Lock-Serialized Writes)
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
        tag::BOOL => (a.raw_payload() != 0) == (b.raw_payload() != 0),
        tag::INT => a.raw_payload() == b.raw_payload(),
        tag::FLOAT => {
            let fa = f64::from_bits(a.raw_payload());
            let fb = f64::from_bits(b.raw_payload());
            (fa.is_nan() && fb.is_nan()) || fa == fb
        }
        tag::BIGINT => unsafe { bigint_eq(a, b) },
        tag::ENUM_VARIANT => {
            let ea = a.as_ptr_unchecked().cast::<EnumVariantObject>();
            let eb = b.as_ptr_unchecked().cast::<EnumVariantObject>();
            unsafe { (*ea).owner == (*eb).owner && (*ea).index == (*eb).index }
        }
        tag::BYTES => match (unsafe { read_bytes_slice(a) }, unsafe {
            read_bytes_slice(b)
        }) {
            (Some(sa), Some(sb)) => sa == sb,
            _ => false,
        },
        tag::TUPLE => {
            let pa = a.as_ptr_unchecked();
            let pb = b.as_ptr_unchecked();
            let ta_obj =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(pa.cast())) };
            let tb_obj =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(pb.cast())) };
            let len = unsafe { *ta_obj.as_ref().len() } as usize;
            if len != unsafe { *tb_obj.as_ref().len() } as usize {
                return false;
            }
            let sa = unsafe { TupleObject::data_ptr_raw(pa) };
            let sb = unsafe { TupleObject::data_ptr_raw(pb) };
            for i in 0..len {
                let va = unsafe { atomic_load_value_relaxed(&raw const (*sa.add(i)).value) };
                let vb = unsafe { atomic_load_value_relaxed(&raw const (*sb.add(i)).value) };
                if !unsafe { map_key_eq_depth(va, vb, depth + 1) } {
                    return false;
                }
            }
            true
        }
        _ => a.raw_payload() == b.raw_payload(),
    }
}

/// Probes a **locked** `MapObject` for `key` with precomputed non-zero `hash`.
///
/// - When `index` is `None` (small map `<= 8`), scans `hashes[0..used]` linearly and
///   returns `Ok((entry_index, None))` if found, or `Err(None)` if absent.
/// - When `index` is `Some`, probes `MapIndexObject::slots` and returns
///   `Ok((entry_index, Some(bucket_index)))` if found, or `Err(Some(first_insert_bucket))`.
unsafe fn map_probe_locked(
    map: *mut MapObject,
    key: Value,
    hash: u32,
) -> Result<(usize, Option<usize>), Option<usize>> {
    let entries_ptr = unsafe { (*map).entries }.expect("map_probe_locked requires entries");
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
    let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
    let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };

    let Some(index_ptr) = (unsafe { (*map).index }) else {
        // Small map linear scan over `0..used`.
        let used = (unsafe { (*map).used } as usize).min(cap);
        for i in 0..used {
            let entry_hash =
                unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Relaxed) };
            if entry_hash == hash {
                let rec = unsafe { &*records.add(i) };
                if unsafe { map_key_eq(rec.key.get_relaxed(), key) } {
                    return Ok((i, None));
                }
            }
        }
        return Err(None);
    };

    let index_raw = index_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let slot_count = unsafe { *index_ptr.as_ref().slot_count() } as usize;
    debug_assert!(slot_count >= 2 && slot_count.is_power_of_two());
    let mask = slot_count - 1;
    let slots = unsafe { MapIndexObject::slots_ptr_raw(index_raw) };

    let mut bucket = (hash as usize) & mask;
    let mut first_tombstone: Option<usize> = None;

    loop {
        let slot = unsafe { (&*slots.add(bucket).cast::<AtomicU64>()).load(Ordering::Relaxed) };
        if slot == MAP_SLOT_EMPTY {
            return Err(Some(first_tombstone.unwrap_or(bucket)));
        }
        if slot == MAP_SLOT_TOMBSTONE {
            if first_tombstone.is_none() {
                first_tombstone = Some(bucket);
            }
        } else {
            let (slot_hash, entry_idx) = unpack_map_slot(slot);
            if slot_hash == hash {
                let entry_hash = unsafe {
                    (&*hashes.add(entry_idx).cast::<AtomicU32>()).load(Ordering::Relaxed)
                };
                if entry_hash == hash {
                    let rec = unsafe { &*records.add(entry_idx) };
                    if unsafe { map_key_eq(rec.key.get_relaxed(), key) } {
                        return Ok((entry_idx, Some(bucket)));
                    }
                }
            }
        }
        bucket = (bucket + 1) & mask;
    }
}

/// Optimistic lock-free probe outcome inside a seqlock reader window.
enum MapProbeOutcome {
    Found(Value),
    NotFound,
    Retry,
}

/// Speculative single probe attempt under an epoch seqlock read snapshot.
///
/// All loads are atomic relaxed and bounds/invariant-checked because a concurrent
/// writer may be mutating the map; the caller validates `(flags & LOCKED) == 0`
/// and `epoch1 == epoch2` after a fence before trusting the result.
unsafe fn map_probe_seqlock_attempt(
    map: *const MapObject,
    key: Value,
    hash: u32,
) -> MapProbeOutcome {
    let len = unsafe { (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) };
    let used = unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Relaxed) }
        as usize;
    // Atomically snapshot `(entries, index)` together via 128-bit load + Acquire fence.
    let (entries_opt, index_opt) = unsafe { snapshot_map_backing(map) };

    if len == 0 {
        return MapProbeOutcome::NotFound;
    }
    let Some(entries_ptr) = entries_opt else {
        return MapProbeOutcome::NotFound;
    };

    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let entries_cap = unsafe {
        (&*entries_raw
            .add(baml_heap2_types::MAP_ENTRIES_CAPACITY_OFFSET)
            .cast::<AtomicU64>())
            .load(Ordering::Relaxed) as usize
    };
    if entries_cap == 0 {
        return MapProbeOutcome::Retry;
    }

    let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
    let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, entries_cap) };

    // Small-map linear scan (`index == None`).
    let Some(index_ptr) = index_opt else {
        let limit = used.min(entries_cap);
        for i in 0..limit {
            let entry_hash =
                unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
            if entry_hash == hash {
                let rec = unsafe { &*records.add(i) };
                let entry_key = rec.key.get_relaxed();
                if unsafe { map_key_eq(entry_key, key) } {
                    return MapProbeOutcome::Found(rec.value.get_relaxed());
                }
            }
        }
        return MapProbeOutcome::NotFound;
    };

    // Indexed open-addressed probing (`index == Some`).
    let index_raw = index_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let slot_count = unsafe {
        (&*index_raw
            .add(baml_heap2_types::MAP_INDEX_SLOT_COUNT_OFFSET)
            .cast::<AtomicU64>())
            .load(Ordering::Relaxed) as usize
    };
    if slot_count < 2 || !slot_count.is_power_of_two() {
        return MapProbeOutcome::Retry;
    }

    let mask = slot_count - 1;
    let slots = unsafe { MapIndexObject::slots_ptr_raw(index_raw) };

    let mut bucket = (hash as usize) & mask;
    for _ in 0..slot_count {
        let slot = unsafe { (&*slots.add(bucket).cast::<AtomicU64>()).load(Ordering::Acquire) };
        if slot == MAP_SLOT_EMPTY {
            return MapProbeOutcome::NotFound;
        }
        if slot != MAP_SLOT_TOMBSTONE {
            let (slot_hash, entry_idx) = unpack_map_slot(slot);
            if slot_hash == hash {
                if entry_idx >= entries_cap {
                    return MapProbeOutcome::Retry;
                }
                let entry_hash = unsafe {
                    (&*hashes.add(entry_idx).cast::<AtomicU32>()).load(Ordering::Relaxed)
                };
                if entry_hash == hash {
                    let rec = unsafe { &*records.add(entry_idx) };
                    let entry_key = rec.key.get_relaxed();
                    if unsafe { map_key_eq(entry_key, key) } {
                        return MapProbeOutcome::Found(rec.value.get_relaxed());
                    }
                }
            }
        }
        bucket = (bucket + 1) & mask;
    }

    MapProbeOutcome::Retry
}

/// Epoch seqlock map lookup: zero atomic writes on uncontended reads,
/// safepoint-aware backoff on writer contention.
unsafe fn map_lookup_seqlock(
    worker: &mut OSWorker,
    r_map: usize,
    r_key: usize,
    hash: u32,
) -> Option<Value> {
    let mut spins: u32 = 0;
    loop {
        let map_ptr = worker
            .get_root(r_map)
            .as_ptr_unchecked()
            .cast::<MapObject>();
        let flags_atom = unsafe { AtomicU8::from_ptr(map_ptr.cast::<u8>().add(1)) };
        let e1 = unsafe { (*map_ptr).epoch.load(Ordering::Acquire) };
        if (flags_atom.load(Ordering::Acquire) & ObjectHeaderFlags::LOCKED.bits()) != 0 {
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
        // Full fence ensures speculative reads complete before checking LOCKED and epoch.
        fence(Ordering::SeqCst);
        let f2 = flags_atom.load(Ordering::Acquire);
        let e2 = unsafe { (*map_ptr).epoch.load(Ordering::Relaxed) };
        if (f2 & ObjectHeaderFlags::LOCKED.bits()) == 0 && e1 == e2 {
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
    let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) };
    i64::from(len)
}

/// Returns `true` if `map` contains `key` (epoch seqlock read).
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

/// Looks up `key` in `map`, returning `Value::NULL` if absent (epoch seqlock read).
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
    throw_panic_message(w, &format!("MapKeyNotFound: key `{k_str}` not found"));
    Value::NULL
}

/// Copies live entries from locked `map` into freshly pre-allocated `(new_entries, new_index)`
/// and installs them on `map` atomically (while caller holds `LOCKED`).
unsafe fn map_install_rehashed_locked(
    map: *mut MapObject,
    new_entries: ThinPtr<MapEntriesObject>,
    new_index: Option<ThinPtr<MapIndexObject>>,
    new_cap: usize,
) {
    unsafe {
        let old_entries_opt = (*map).entries;
        let old_used = (*map).used as usize;
        let dst_raw = new_entries.addr().as_ptr().cast::<u8>();
        let dst_records = MapEntriesObject::records_ptr_raw(dst_raw);
        let dst_hashes = MapEntriesObject::hashes_ptr_raw(dst_raw, new_cap);

        let (dst_slots_opt, mask_usize) = match new_index {
            Some(idx_ptr) => {
                let idx_raw = idx_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let slot_count = *idx_ptr.as_ref().slot_count() as usize;
                (Some(MapIndexObject::slots_ptr_raw(idx_raw)), slot_count - 1)
            }
            None => (None, 0),
        };

        let mut new_used = 0usize;
        if let Some(old_entries) = old_entries_opt {
            let old_raw = old_entries.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let old_cap = *old_entries.as_ref().capacity() as usize;
            let limit = old_used.min(old_cap);
            let src_records = MapEntriesObject::records_ptr_raw(old_raw);
            let src_hashes = MapEntriesObject::hashes_ptr_raw(old_raw, old_cap);
            for i in 0..limit {
                let h = *src_hashes.add(i);
                if h == 0 {
                    continue;
                }
                let src_rec = &*src_records.add(i);
                let key = src_rec.key.get_relaxed();
                let val = src_rec.value.get_relaxed();
                let dst_rec = &*dst_records.add(new_used);
                dst_rec.key.store_pub(key);
                dst_rec.value.store_pub(val);
                *dst_hashes.add(new_used) = h;

                if let Some(dst_slots) = dst_slots_opt {
                    let mut b = (h as usize) & mask_usize;
                    while *dst_slots.add(b) != MAP_SLOT_EMPTY {
                        b = (b + 1) & mask_usize;
                    }
                    let rec_u32 = u32::try_from(new_used).expect("map entry count exceeds u32");
                    *dst_slots.add(b) = pack_map_slot(h, rec_u32);
                }
                new_used += 1;
            }
        }

        // Publish `(new_entries, new_index)` atomically in ONE 128-bit publication-safe store.
        publish_map_backing(map, Some(new_entries), new_index);
        #[allow(clippy::cast_possible_truncation)]
        let mask_u32 = mask_usize as u32;
        let used_u32 = u32::try_from(new_used).expect("map entry count fits in u32");
        (&*(&raw const (*map).mask).cast::<AtomicU32>()).store(mask_u32, Ordering::Release);
        (&*(&raw const (*map).used).cast::<AtomicU32>()).store(used_u32, Ordering::Release);
        (&*(&raw const (*map).len).cast::<AtomicU32>()).store(used_u32, Ordering::Release);
    }
}

/// Inserts or updates `(key, val)` in `map` while preserving insertion order.
///
/// Uses `ObjectHeaderFlags::LOCKED` for writer serialization, optimistic pre-allocation
/// (NEVER allocates or triggers GC while holding the lock), and bumps `MapObject::epoch`
/// on unlock.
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
        let entries_opt = unsafe { (*obj).entries };

        // Case 1: uninitialized map -> pre-allocate small entries (cap = 4, no index) outside lock.
        let Some(entries_ptr) = entries_opt else {
            unsafe { unlock_container(obj) };
            let init_cap = 4usize;
            let new_entries = w.alloc_map_entries(init_cap);
            let r_entries = w.push_root(Value::from_ptr(
                tag::MAP_ENTRIES,
                new_entries.addr().as_ptr().cast::<u8>(),
            ));

            let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
            if unsafe { (*obj).entries.is_none() } {
                let ne_raw = w.get_root(r_entries).as_ptr_unchecked();
                let ne = unsafe {
                    ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(ne_raw.cast()))
                };
                unsafe {
                    map_install_rehashed_locked(obj, ne, None, init_cap);
                    unlock_map_bump_version(obj);
                }
            } else {
                unsafe { unlock_container(obj) };
            }
            w.pop_roots_to(r_entries);
            continue;
        };

        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;

        // Case 2: probe existing entries under lock.
        let cur_key = w.get_root(r_key);
        match unsafe { map_probe_locked(obj, cur_key, hash) } {
            Ok((existing_idx, _bucket)) => {
                let cur_val = w.get_root(r_val);
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                unsafe {
                    let rec = &*MapEntriesObject::records_ptr_raw(entries_raw).add(existing_idx);
                    rec.value.store_pub(cur_val);
                    unlock_map_bump_version(obj);
                }
                w.pop_roots_to(mark);
                return;
            }
            Err(bucket_opt) => {
                let used = unsafe { (*obj).used } as usize;
                let live = unsafe { (*obj).len } as usize;
                let index_opt = unsafe { (*obj).index };
                #[allow(clippy::cast_possible_truncation)]
                let needs_rehash = match index_opt {
                    Some(idx_ptr) => {
                        let slot_count = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
                        used >= cap || (used + 1) * 10 > slot_count * 7
                    }
                    None => used >= cap,
                };

                if needs_rehash {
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
                    let r_entries = w.push_root(Value::from_ptr(
                        tag::MAP_ENTRIES,
                        new_entries.addr().as_ptr().cast::<u8>(),
                    ));
                    let r_index = if next_cap > SMALL_MAP_MAX_CAP {
                        let new_index = w.alloc_map_index((next_cap * 2).next_power_of_two());
                        Some(w.push_root(Value::from_ptr(
                            tag::MAP_INDEX,
                            new_index.addr().as_ptr().cast::<u8>(),
                        )))
                    } else {
                        None
                    };

                    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
                    let cur_used = unsafe { (*obj).used } as usize;
                    let cur_live = unsafe { (*obj).len } as usize;
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { (*obj).entries }
                        .map_or(0, |e| unsafe { *e.as_ref().capacity() } as usize);
                    #[allow(clippy::cast_possible_truncation)]
                    let still_needs_rehash = match unsafe { (*obj).index } {
                        Some(idx_ptr) => {
                            let sc = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
                            cur_used >= cur_cap || (cur_used + 1) * 10 > sc * 7
                        }
                        None => cur_used >= cur_cap,
                    };

                    if still_needs_rehash && cur_live < next_cap {
                        let ne_raw = w.get_root(r_entries).as_ptr_unchecked();
                        let ne = unsafe {
                            ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                                ne_raw.cast(),
                            ))
                        };
                        let ni = r_index.map(|ri| {
                            let ni_raw = w.get_root(ri).as_ptr_unchecked();
                            unsafe {
                                ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(
                                    ni_raw.cast(),
                                ))
                            }
                        });
                        unsafe {
                            map_install_rehashed_locked(obj, ne, ni, next_cap);
                            unlock_map_bump_version(obj);
                        }
                    } else {
                        unsafe { unlock_container(obj) };
                    }
                    w.pop_roots_to(r_entries);
                    continue;
                }

                // Direct insert into available slot under lock.
                let Ok(used_u32) = u32::try_from(used) else {
                    unsafe { unlock_container(obj) };
                    w.pop_roots_to(mark);
                    w.throw_message("MapCapacityExceeded: map entry index exceeds u32");
                    return;
                };
                let cur_val = w.get_root(r_val);
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                unsafe {
                    let rec = &*MapEntriesObject::records_ptr_raw(entries_raw).add(used);
                    let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
                    rec.key.store_pub(cur_key);
                    rec.value.store_pub(cur_val);
                    (&*hashes.add(used).cast::<AtomicU32>()).store(hash, Ordering::Release);
                    if let (Some(idx_ptr), Some(bucket)) = (index_opt, bucket_opt) {
                        fence(Ordering::Release);
                        let slots =
                            MapIndexObject::slots_ptr_raw(idx_ptr.addr().as_ptr().cast::<u8>());
                        (&*slots.add(bucket).cast::<AtomicU64>())
                            .store(pack_map_slot(hash, used_u32), Ordering::Release);
                    }
                    (&*(&raw const (*obj).used).cast::<AtomicU32>())
                        .store(used_u32 + 1, Ordering::Release);
                    #[allow(clippy::cast_possible_truncation)]
                    (&*(&raw const (*obj).len).cast::<AtomicU32>())
                        .store((live + 1) as u32, Ordering::Release);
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
    let Some(entries_ptr) = (unsafe { (*obj).entries }) else {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    };
    if unsafe { (*obj).len } == 0 {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    }

    let cur_key = w.get_root(r_key);
    let removed = match unsafe { map_probe_locked(obj, cur_key, hash) } {
        Ok((entry_idx, bucket_opt)) => unsafe {
            let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let cap = *entries_ptr.as_ref().capacity() as usize;
            let rec = &*MapEntriesObject::records_ptr_raw(entries_raw).add(entry_idx);
            let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
            let old_val = rec.value.get_relaxed();
            (&*hashes.add(entry_idx).cast::<AtomicU32>()).store(0, Ordering::Release);
            rec.key.store_pub(Value::NULL);
            rec.value.store_pub(Value::NULL);
            if let (Some(idx_ptr), Some(bucket)) = ((*obj).index, bucket_opt) {
                let slots = MapIndexObject::slots_ptr_raw(idx_ptr.addr().as_ptr().cast::<u8>());
                (&*slots.add(bucket).cast::<AtomicU64>())
                    .store(MAP_SLOT_TOMBSTONE, Ordering::Release);
            }
            let new_len = (*obj).len.saturating_sub(1);
            (&*(&raw const (*obj).len).cast::<AtomicU32>()).store(new_len, Ordering::Release);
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
/// Pre-allocates the output array outside the lock, then takes a consistent
/// snapshot under a brief lock critical section (retrying if the map grew
/// concurrently between pre-allocation and lock acquisition).
pub unsafe fn map_keys(w: &mut OSWorker, map: Value) -> Value {
    if map.type_id() != tag::MAP {
        return w.alloc_array(0, None);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = w.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let key_ty = unsafe { (*obj).key_ty };

        let out = w.alloc_array(len, key_ty);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len } as usize;
        let dst_arr = w.get_root(r_out).as_ptr_unchecked().cast::<ArrayObject>();
        #[allow(clippy::cast_possible_truncation)]
        let dst_cap =
            unsafe { (*dst_arr).ptr }.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        if cur_len > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            if cur_len > 0
                && let Some(entries_ptr) = (*cur_map).entries
                && let Some(dst_st) = (*dst_arr).ptr
            {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let cap = *entries_ptr.as_ref().capacity() as usize;
                let limit = ((*cur_map).used as usize).min(cap);
                let records = MapEntriesObject::records_ptr_raw(entries_raw);
                let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
                let dst = ArrayStorageObject::data_ptr_raw(dst_st.addr().as_ptr().cast::<u8>());
                let mut written = 0usize;
                for i in 0..limit {
                    if written >= dst_cap {
                        break;
                    }
                    if *hashes.add(i) != 0 {
                        let rec = &*records.add(i);
                        (*dst.add(written)).store_pub(rec.key.get_relaxed());
                        written += 1;
                    }
                }
                publish_array_len_and_storage(dst_arr, written, Some(dst_st));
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
/// Pre-allocates the output array outside the lock, then takes a consistent
/// snapshot under a brief lock critical section (retrying if the map grew
/// concurrently between pre-allocation and lock acquisition).
pub unsafe fn map_values(w: &mut OSWorker, map: Value) -> Value {
    if map.type_id() != tag::MAP {
        return w.alloc_array(0, None);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = w.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let val_ty = unsafe { (*obj).value_ty };

        let out = w.alloc_array(len, val_ty);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len } as usize;
        let dst_arr = w.get_root(r_out).as_ptr_unchecked().cast::<ArrayObject>();
        #[allow(clippy::cast_possible_truncation)]
        let dst_cap =
            unsafe { (*dst_arr).ptr }.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        if cur_len > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            if cur_len > 0
                && let Some(entries_ptr) = (*cur_map).entries
                && let Some(dst_st) = (*dst_arr).ptr
            {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let cap = *entries_ptr.as_ref().capacity() as usize;
                let limit = ((*cur_map).used as usize).min(cap);
                let records = MapEntriesObject::records_ptr_raw(entries_raw);
                let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
                let dst = ArrayStorageObject::data_ptr_raw(dst_st.addr().as_ptr().cast::<u8>());
                let mut written = 0usize;
                for i in 0..limit {
                    if written >= dst_cap {
                        break;
                    }
                    if *hashes.add(i) != 0 {
                        let rec = &*records.add(i);
                        (*dst.add(written)).store_pub(rec.value.get_relaxed());
                        written += 1;
                    }
                }
                publish_array_len_and_storage(dst_arr, written, Some(dst_st));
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
/// `ClassObject::hooks.eq` when defined and guarded against cycles.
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
        tag::BOOL => (lhs.raw_payload() != 0) == (rhs.raw_payload() != 0),
        tag::INT => lhs.raw_payload() == rhs.raw_payload(),
        tag::FLOAT => {
            let a = f64::from_bits(lhs.raw_payload());
            let b = f64::from_bits(rhs.raw_payload());
            a == b
        }
        tag::BIGINT => unsafe { bigint_eq(lhs, rhs) },
        tag::ENUM_VARIANT => {
            let a = lhs.as_ptr_unchecked().cast::<EnumVariantObject>();
            let b = rhs.as_ptr_unchecked().cast::<EnumVariantObject>();
            unsafe { (*a).owner == (*b).owner && (*a).index == (*b).index }
        }
        tag::INSTANCE => {
            let la_raw = lhs.as_ptr_unchecked();
            let rb_raw = rhs.as_ptr_unchecked();
            let la = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(la_raw.cast()))
            };
            let rb = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(rb_raw.cast()))
            };
            let ca = unsafe { *la.as_ref().class() };
            let cb = unsafe { *rb.as_ref().class() };
            let ca_ref = unsafe { ca.as_ref() };

            if lhs.raw_payload() == rhs.raw_payload() && ca_ref.hooks().eq.is_none() {
                return true;
            }
            if ca != cb {
                return false;
            }

            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);

            if let Some(eq_fn) = ca_ref.hooks().eq {
                let mut out = Value::NULL;
                let (lh, lp) = w.get_root(rl).to_parts();
                let (rh, rp) = w.get_root(rr).to_parts();
                let w_ptr = ptr::from_mut(w).cast::<c_void>();
                unsafe { eq_fn(w_ptr, lh, lp, rh, rp, &raw mut out) };
                w.pop_roots_to(mark);
                return out.as_bool().unwrap_or(false);
            }

            let type_args = usize::from(*ca_ref.type_args());
            let field_count = usize::from(*ca_ref.field_count());
            for i in 0..field_count {
                let cur_l = w.get_root(rl).as_ptr_unchecked();
                let cur_r = w.get_root(rr).as_ptr_unchecked();
                let vl = unsafe {
                    (*InstanceObject::slots_ptr_raw(cur_l).add(type_args + i)).get_relaxed()
                };
                let vr = unsafe {
                    (*InstanceObject::slots_ptr_raw(cur_r).add(type_args + i)).get_relaxed()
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
            if lhs.raw_payload() == rhs.raw_payload() {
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
                let (Some(stl), Some(str_)) = (sl, sr) else {
                    w.pop_roots_to(mark);
                    return false;
                };
                let dl =
                    unsafe { ArrayStorageObject::data_ptr_raw(stl.addr().as_ptr().cast::<u8>()) };
                let dr =
                    unsafe { ArrayStorageObject::data_ptr_raw(str_.addr().as_ptr().cast::<u8>()) };
                let vl = unsafe { (*dl.add(i)).get_relaxed() };
                let vr = unsafe { (*dr.add(i)).get_relaxed() };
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
            if lhs.raw_payload() == rhs.raw_payload() {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let cur_l = w.get_root(rl).as_ptr_unchecked().cast::<MapObject>();
            let cur_r = w.get_root(rr).as_ptr_unchecked().cast::<MapObject>();
            let len_l = unsafe {
                (&*(&raw const (*cur_l).len).cast::<AtomicU32>()).load(Ordering::Acquire)
            };
            let len_r = unsafe {
                (&*(&raw const (*cur_r).len).cast::<AtomicU32>()).load(Ordering::Acquire)
            };
            if len_l != len_r {
                w.pop_roots_to(mark);
                return false;
            }
            let (entries_opt, _) = unsafe { snapshot_map_backing(cur_l) };
            let used = unsafe {
                (&*(&raw const (*cur_l).used).cast::<AtomicU32>()).load(Ordering::Acquire)
            } as usize;
            if let Some(entries_ptr) = entries_opt
                && used > 0
            {
                #[allow(clippy::cast_possible_truncation)]
                let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
                let limit = used.min(cap);
                let r_entries = w.push_root(Value::from_ptr(
                    tag::MAP_ENTRIES,
                    entries_ptr.addr().as_ptr().cast::<u8>(),
                ));
                for i in 0..limit {
                    let cur_entries_raw = w.get_root(r_entries).as_ptr_unchecked();
                    let cur_entries = unsafe {
                        ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                            cur_entries_raw.cast(),
                        ))
                    };
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { *cur_entries.as_ref().capacity() } as usize;
                    if i >= cur_cap {
                        break;
                    }
                    let hashes =
                        unsafe { MapEntriesObject::hashes_ptr_raw(cur_entries_raw, cur_cap) };
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec =
                        unsafe { &*MapEntriesObject::records_ptr_raw(cur_entries_raw).add(i) };
                    let entry_key = rec.key.get_relaxed();
                    let entry_val = rec.value.get_relaxed();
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
            if lhs.raw_payload() == rhs.raw_payload() {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let lt_raw = lhs.as_ptr_unchecked();
            let rt_raw = rhs.as_ptr_unchecked();
            let lt =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(lt_raw.cast())) };
            let rt =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(rt_raw.cast())) };
            let len = unsafe { *lt.as_ref().len() } as usize;
            if len != unsafe { *rt.as_ref().len() } as usize {
                w.pop_roots_to(mark);
                return false;
            }
            for i in 0..len {
                let cur_l = w.get_root(rl).as_ptr_unchecked();
                let cur_r = w.get_root(rr).as_ptr_unchecked();
                let sl = unsafe { TupleObject::data_ptr_raw(cur_l) };
                let sr = unsafe { TupleObject::data_ptr_raw(cur_r) };
                let vl = unsafe { atomic_load_value_relaxed(&raw const (*sl.add(i)).value) };
                let vr = unsafe { atomic_load_value_relaxed(&raw const (*sr.add(i)).value) };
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
        _ => lhs.raw_payload() == rhs.raw_payload(),
    }
}

/// Checks whether `val` satisfies `ty` at runtime (BAML `is` operator).
pub unsafe fn is_type(w: &mut OSWorker, val: Value, ty: *const TypeObject) -> bool {
    if ty.is_null() {
        return true;
    }
    let realized = unsafe { &(*ty).ty };
    unsafe { is_type_realized(w, val, realized, 0) }
}

unsafe fn matches_class_head(val: Value, head: TypeHead) -> bool {
    let target_cls = unsafe { head.declaration.cast::<ClassObject>() };
    match val.type_id() {
        tag::INSTANCE => {
            let raw = val.as_ptr_unchecked();
            if raw.is_null() {
                return false;
            }
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let inst_ref = unsafe { inst.as_ref() };
            *inst_ref.class() == target_cls
                || (head.type_tag.raw() != 0 && *inst_ref.type_tag() == head.type_tag)
        }
        tag::RUST_INSTANCE => {
            let raw = val.as_ptr_unchecked();
            if raw.is_null() {
                return false;
            }
            let inst = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let inst_ref = unsafe { inst.as_ref() };
            *inst_ref.class() == target_cls
                || (head.type_tag.raw() != 0 && *inst_ref.type_tag() == head.type_tag)
        }
        _ => false,
    }
}

unsafe fn matches_enum_head(val: Value, head: TypeHead) -> bool {
    if val.type_id() != tag::ENUM_VARIANT {
        return false;
    }
    let ptr = val.as_ptr_unchecked();
    if ptr.is_null() {
        return false;
    }
    let ev = ptr.cast::<EnumVariantObject>();
    let target_enum = unsafe { head.declaration.cast::<EnumObject>() };
    unsafe {
        (*ev).owner == target_enum || (head.type_tag.raw() != 0 && (*ev).type_tag == head.type_tag)
    }
}

unsafe fn matches_literal(val: Value, lit: &Literal) -> bool {
    match lit {
        Literal::Int(n) => val.as_int() == Some(*n),
        Literal::Bool(b) => val.as_bool() == Some(*b),
        Literal::String(s) => (unsafe { read_str(val) }) == Some(s.as_str()),
        Literal::Float(s) => val
            .as_float()
            .zip(s.parse::<f64>().ok())
            .is_some_and(|(a, b)| a == b),
        Literal::Bigint(expected) => {
            val.type_id() == tag::BIGINT && unsafe { bigint_to_num(val) } == *expected
        }
    }
}

pub(crate) unsafe fn is_type_realized(
    w: &mut OSWorker,
    val: Value,
    ty: &RealizedTy<TypeHead>,
    depth: usize,
) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        return false;
    }
    match ty {
        RealizedTy::Unknown => true,
        RealizedTy::Never => false,
        RealizedTy::Null => val.is_null(),
        RealizedTy::Bool => val.type_id() == tag::BOOL,
        RealizedTy::Int => val.type_id() == tag::INT,
        RealizedTy::Float => val.type_id() == tag::FLOAT,
        RealizedTy::String => val.is_string(),
        RealizedTy::Uint8Array => val.type_id() == tag::BYTES,
        RealizedTy::Bigint => val.type_id() == tag::BIGINT,
        RealizedTy::Type => val.type_id() == tag::TYPE,
        RealizedTy::Function { .. } => tag::is_callable_tag(val.type_id()),
        RealizedTy::Future(..) => val.type_id() == tag::FUTURE,
        RealizedTy::Class(head, _args) => unsafe { matches_class_head(val, *head) },
        RealizedTy::Enum(head) => unsafe { matches_enum_head(val, *head) },
        RealizedTy::EnumVariant(head, variant_name) => {
            if !unsafe { matches_enum_head(val, *head) } {
                return false;
            }
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            (unsafe { &*(*ev).name }) == variant_name.as_str()
        }
        RealizedTy::Interface(head, _args, _assoc) => {
            let iface = unsafe { head.declaration.cast::<InterfaceObject>() };
            unsafe { resolve_interface_rule_depth(w, val, iface, depth + 1).is_some() }
        }
        RealizedTy::Union(members) => members
            .iter()
            .any(|m| unsafe { is_type_realized(w, val, m, depth + 1) }),
        RealizedTy::List(elem_ty) => {
            if val.type_id() != tag::ARRAY {
                return false;
            }
            let arr = val.as_ptr_unchecked().cast::<ArrayObject>();
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if len == 0 {
                return true;
            }
            let Some(st) = storage else {
                return false;
            };
            let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
            for i in 0..len {
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if !unsafe { is_type_realized(w, elem, elem_ty, depth + 1) } {
                    return false;
                }
            }
            true
        }
        RealizedTy::Map { key, value } => {
            if val.type_id() != tag::MAP {
                return false;
            }
            let map = val.as_ptr_unchecked().cast::<MapObject>();
            let (entries_opt, _) = unsafe { snapshot_map_backing(map) };
            let used =
                unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            let Some(entries_ptr) = entries_opt else {
                return true;
            };
            if used == 0 {
                return true;
            }
            let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            let limit = used.min(cap);
            let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
            let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };
            for i in 0..limit {
                let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                if h == 0 {
                    continue;
                }
                let rec = unsafe { &*records.add(i) };
                let k = rec.key.get_relaxed();
                let v = rec.value.get_relaxed();
                if !unsafe { is_type_realized(w, k, key, depth + 1) }
                    || !unsafe { is_type_realized(w, v, value, depth + 1) }
                {
                    return false;
                }
            }
            true
        }
        RealizedTy::Tuple(elem_tys) => {
            if val.type_id() != tag::TUPLE {
                return false;
            }
            let raw = val.as_ptr_unchecked();
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            if len != elem_tys.len() {
                return false;
            }
            let slots = unsafe { TupleObject::data_ptr_raw(raw) };
            for (i, elem_ty) in elem_tys.iter().enumerate() {
                let elem = unsafe { atomic_load_value_relaxed(&raw const (*slots.add(i)).value) };
                if !unsafe { is_type_realized(w, elem, elem_ty, depth + 1) } {
                    return false;
                }
            }
            true
        }
        RealizedTy::Literal(lit, _) => unsafe { matches_literal(val, lit) },
        RealizedTy::Resource | RealizedTy::PromptAst | RealizedTy::TypeAlias(..) => false,
    }
}

unsafe fn matches_ty_template_head(
    w: &mut OSWorker,
    val: Value,
    pat: &TyTemplate<TypeHead>,
    depth: usize,
) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        return false;
    }
    match pat {
        TyTemplate::Unknown | TyTemplate::TypeArgRef(_) => true,
        TyTemplate::Never => false,
        TyTemplate::Null => val.is_null(),
        TyTemplate::Bool => val.type_id() == tag::BOOL,
        TyTemplate::Int => val.type_id() == tag::INT,
        TyTemplate::Float => val.type_id() == tag::FLOAT,
        TyTemplate::String => val.is_string(),
        TyTemplate::Uint8Array => val.type_id() == tag::BYTES,
        TyTemplate::Bigint => val.type_id() == tag::BIGINT,
        TyTemplate::Type => val.type_id() == tag::TYPE,
        TyTemplate::Function { .. } => tag::is_callable_tag(val.type_id()),
        TyTemplate::Future(..) => val.type_id() == tag::FUTURE,
        TyTemplate::Class(head, _args) => unsafe { matches_class_head(val, *head) },
        TyTemplate::Enum(head) => unsafe { matches_enum_head(val, *head) },
        TyTemplate::EnumVariant(head, variant_name) => {
            if !unsafe { matches_enum_head(val, *head) } {
                return false;
            }
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            (unsafe { &*(*ev).name }) == variant_name.as_str()
        }
        TyTemplate::Interface(head, _args, _assoc) => {
            let iface = unsafe { head.declaration.cast::<InterfaceObject>() };
            unsafe { resolve_interface_rule_depth(w, val, iface, depth + 1).is_some() }
        }
        TyTemplate::Union(members) => members
            .iter()
            .any(|m| unsafe { matches_ty_template_head(w, val, m, depth + 1) }),
        TyTemplate::List(elem_pat) => {
            if val.type_id() != tag::ARRAY {
                return false;
            }
            if matches!(
                elem_pat.as_ref(),
                TyTemplate::TypeArgRef(_) | TyTemplate::Unknown
            ) {
                return true;
            }
            let arr = val.as_ptr_unchecked().cast::<ArrayObject>();
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if len == 0 {
                return true;
            }
            let Some(st) = storage else {
                return false;
            };
            let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
            for i in 0..len {
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if !unsafe { matches_ty_template_head(w, elem, elem_pat, depth + 1) } {
                    return false;
                }
            }
            true
        }
        TyTemplate::Map { key, value } => {
            if val.type_id() != tag::MAP {
                return false;
            }
            if matches!(
                key.as_ref(),
                TyTemplate::TypeArgRef(_) | TyTemplate::Unknown
            ) && matches!(
                value.as_ref(),
                TyTemplate::TypeArgRef(_) | TyTemplate::Unknown
            ) {
                return true;
            }
            let map = val.as_ptr_unchecked().cast::<MapObject>();
            let (entries_opt, _) = unsafe { snapshot_map_backing(map) };
            let used =
                unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            let Some(entries_ptr) = entries_opt else {
                return true;
            };
            if used == 0 {
                return true;
            }
            let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            let limit = used.min(cap);
            let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
            let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };
            for i in 0..limit {
                let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                if h == 0 {
                    continue;
                }
                let rec = unsafe { &*records.add(i) };
                if !unsafe { matches_ty_template_head(w, rec.key.get_relaxed(), key, depth + 1) }
                    || !unsafe {
                        matches_ty_template_head(w, rec.value.get_relaxed(), value, depth + 1)
                    }
                {
                    return false;
                }
            }
            true
        }
        TyTemplate::Tuple(elem_pats) => {
            if val.type_id() != tag::TUPLE {
                return false;
            }
            let raw = val.as_ptr_unchecked();
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            if len != elem_pats.len() {
                return false;
            }
            let slots = unsafe { TupleObject::data_ptr_raw(raw) };
            for (i, elem_pat) in elem_pats.iter().enumerate() {
                let elem = unsafe { atomic_load_value_relaxed(&raw const (*slots.add(i)).value) };
                if !unsafe { matches_ty_template_head(w, elem, elem_pat, depth + 1) } {
                    return false;
                }
            }
            true
        }
        TyTemplate::Literal(lit, _) => unsafe { matches_literal(val, lit) },
        TyTemplate::AssociatedTypeProjection { .. }
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::TypeAlias(..) => false,
    }
}

// ============================================================================
// Open-World Virtual Dispatch
// ============================================================================

/// Finds the first [`ImplRuleObject`] in `iface` matching `val`.
pub unsafe fn resolve_interface_rule(
    w: &mut OSWorker,
    val: Value,
    iface: ThinPtr<InterfaceObject>,
) -> Option<*const ImplRuleObject> {
    unsafe { resolve_interface_rule_depth(w, val, iface, 0) }
}

unsafe fn resolve_interface_rule_depth(
    w: &mut OSWorker,
    val: Value,
    iface: ThinPtr<InterfaceObject>,
    depth: usize,
) -> Option<*const ImplRuleObject> {
    if depth >= MAX_RECURSION_DEPTH {
        return None;
    }
    let iface_ref = unsafe { iface.as_ref() };

    let static_rules = unsafe { iface_ref.static_rules().as_slice_unchecked() };
    for rule in static_rules {
        if unsafe { matches_ty_template_head(w, val, &rule.for_ty_pattern, depth + 1) } {
            return Some(ptr::from_ref(rule));
        }
    }

    if let Ok(guard) = iface_ref.dynamic_rules().read()
        && let Some(table_ptr) = *guard
    {
        let table_ref = unsafe { table_ptr.as_ref() };
        for &rule_ptr in table_ref.rules() {
            let rule = unsafe { &*rule_ptr.as_ref() };
            if unsafe { matches_ty_template_head(w, val, &rule.for_ty_pattern, depth + 1) } {
                return Some(ptr::from_ref(rule));
            }
        }
    }

    None
}

/// Resolves the [`TrampolineFn`] pointer for an interface virtual call without
/// invoking it, keeping zero Rust frames on `BexTaskStack` when the target
/// method suspends or migrates across `OSWorker`s.
///
/// Returns null (with `w.has_exception() == true`) if no implementation exists.
pub unsafe fn resolve_virtual_trampoline(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    method_idx: u32,
) -> *const c_void {
    let Some(iface_ptr) = iface else {
        w.throw_message(&format!(
            "VirtualCallError: no implementation of `<null>` method #{method_idx}"
        ));
        return ptr::null();
    };
    let idx = method_idx as usize;
    let iface_ref = unsafe { iface_ptr.as_ref() };

    let fn_ptr = if let Some(rule_ptr) = unsafe { resolve_interface_rule(w, receiver, iface_ptr) } {
        let rule = unsafe { &*rule_ptr };
        let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
        let rule_fn = rule_methods
            .get(idx)
            .and_then(Option::as_ref)
            .map(|m| unsafe { m.function.as_ref().entry.as_ptr() });

        rule_fn.or_else(|| {
            iface_ref
                .methods()
                .get(idx)
                .and_then(|m| m.default_fn)
                .map(|f| unsafe { f.as_ref().entry.as_ptr() })
        })
    } else {
        None
    };

    match fn_ptr {
        Some(p) => p.cast::<c_void>(),
        None => {
            let iface_name = iface_ref.name();
            w.throw_message(&format!(
                "VirtualCallError: no implementation of `{iface_name}` method #{method_idx}"
            ));
            ptr::null()
        }
    }
}

/// Dispatches an interface method call on `receiver` via `iface`'s implementation rules,
/// rooting every non-`OMITTED` entry in the argument buffer in place across GC.
pub unsafe fn virtual_call(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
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

/// Reads an interface field from `receiver` via `iface`'s rule `field_links`.
pub unsafe fn virtual_field_get(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    field_idx: u32,
) -> Value {
    if receiver.type_id() != tag::INSTANCE {
        w.throw_message("VirtualFieldError: receiver is not a class instance");
        return Value::NULL;
    }
    let Some(iface_ptr) = iface else {
        w.throw_message("VirtualFieldError: null interface");
        return Value::NULL;
    };
    let Some(rule_ptr) = (unsafe { resolve_interface_rule(w, receiver, iface_ptr) }) else {
        w.throw_message("VirtualFieldError: receiver does not implement interface");
        return Value::NULL;
    };
    let field_links = unsafe { (*rule_ptr).field_links.as_slice_unchecked() };
    let Some(&slot) = field_links.get(field_idx as usize) else {
        w.throw_message("VirtualFieldError: field index out of range");
        return Value::NULL;
    };
    let slot_idx = slot.raw() as usize;
    let raw = receiver.as_ptr_unchecked();
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let slot_count = usize::from(*inst_ref.type_args()) + usize::from(*inst_ref.fields());
    if slot_idx >= slot_count {
        w.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
        return Value::NULL;
    }
    unsafe { (*InstanceObject::slots_ptr_raw(raw).add(slot_idx)).get_relaxed() }
}

/// Writes an interface field on `receiver` via `iface`'s rule `field_links`.
pub unsafe fn virtual_field_set(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    field_idx: u32,
    val: Value,
) {
    if receiver.type_id() != tag::INSTANCE {
        w.throw_message("VirtualFieldError: receiver is not a class instance");
        return;
    }
    let Some(iface_ptr) = iface else {
        w.throw_message("VirtualFieldError: null interface");
        return;
    };
    let Some(rule_ptr) = (unsafe { resolve_interface_rule(w, receiver, iface_ptr) }) else {
        w.throw_message("VirtualFieldError: receiver does not implement interface");
        return;
    };
    let field_links = unsafe { (*rule_ptr).field_links.as_slice_unchecked() };
    let Some(&slot) = field_links.get(field_idx as usize) else {
        w.throw_message("VirtualFieldError: field index out of range");
        return;
    };
    let slot_idx = slot.raw() as usize;
    let raw = receiver.as_ptr_unchecked();
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let slot_count = usize::from(*inst_ref.type_args()) + usize::from(*inst_ref.fields());
    if slot_idx >= slot_count {
        w.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
        return;
    }
    unsafe {
        (*InstanceObject::slots_ptr_raw(raw).add(slot_idx)).store_pub(val);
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

/// Clears all elements from an array (`len = 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_clear(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
) {
    unsafe {
        array_clear(&mut *worker, Value::from_parts(arr_hdr, arr_pay));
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

/// Returns `true` if `map` contains `key` (epoch seqlock read).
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

/// C-ABI export resolving a virtual call's `TrampolineFn` pointer without
/// invoking it, so compiled code invokes the trampoline directly with zero Rust
/// frames on `BexTaskStack` across suspension/migration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_resolve(
    worker: *mut OSWorker,
    recv_hdr: usize,
    recv_pay: usize,
    iface: Option<ThinPtr<InterfaceObject>>,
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

/// Dispatches an interface method call on `receiver`, writing the result to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_call(
    worker: *mut OSWorker,
    recv_hdr: usize,
    recv_pay: usize,
    iface: Option<ThinPtr<InterfaceObject>>,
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
    iface: Option<ThinPtr<InterfaceObject>>,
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
    iface: Option<ThinPtr<InterfaceObject>>,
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

/// Raises a runtime panic message with `ValueHeaderFlags::IS_PANIC` set so
/// `catch (e) { baml.errors.Panic => ... }` and wildcard panic-skipping recognize it.
fn throw_panic_message(w: &mut OSWorker, msg: &str) {
    let val = w.alloc_string(msg).with_panic();
    w.set_exception(val);
}

/// Raises a runtime panic message with formatted context on `worker`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_panic(worker: *mut OSWorker, msg_ptr: *const u8, msg_len: usize) {
    let w = unsafe { &mut *worker };
    let msg = unsafe { raw_str(msg_ptr, msg_len) };
    let formatted = format!("panic: {msg}");
    let val = w.alloc_string(&formatted).with_panic();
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

/// Writes a formatted BAML [`Value`] to stdout with no trailing newline and flushes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_print(worker: *mut OSWorker, val_hdr: usize, val_pay: usize) {
    let w = unsafe { &mut *worker };
    if let Some(s) = unsafe { format_value_to_string(w, Value::from_parts(val_hdr, val_pay)) } {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
    }
}

/// Writes a formatted BAML [`Value`] to stderr with no trailing newline and flushes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_eprint(worker: *mut OSWorker, val_hdr: usize, val_pay: usize) {
    let w = unsafe { &mut *worker };
    if let Some(s) = unsafe { format_value_to_string(w, Value::from_parts(val_hdr, val_pay)) } {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(s.as_bytes());
        let _ = err.flush();
    }
}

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
    let arr = w.alloc_array(argv_snapshot.len(), None);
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
// BigInt Arithmetic & Conversion Natives (Two's-Complement `BigIntObject`)
// ============================================================================

/// Reads a `BIGINT` (or `INT`) [`Value`] into a `num_bigint::BigInt`.
pub unsafe fn bigint_to_num(val: Value) -> BigInt {
    match val.type_id() {
        tag::INT => BigInt::from(val.as_int().unwrap_or(0)),
        tag::BIGINT => {
            let raw = val.as_ptr_unchecked();
            if raw.is_null() {
                return BigInt::from(0);
            }
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            #[allow(clippy::cast_possible_truncation)]
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            if count == 0 {
                return BigInt::from(0);
            }
            let limbs = unsafe { BigIntObject::limbs_ptr_raw(raw) };
            let bytes = unsafe { std::slice::from_raw_parts(limbs.cast::<u8>(), count * 8) };
            BigInt::from_signed_bytes_le(bytes)
        }
        _ => BigInt::from(0),
    }
}

/// Allocates a canonical two's-complement [`BigIntObject`] from a `num_bigint::BigInt`.
pub fn alloc_num_bigint(w: &mut OSWorker, v: &BigInt) -> Value {
    let (sign, digits) = v.to_u64_digits();
    if digits.is_empty() || sign == Sign::NoSign {
        w.alloc_bigint_twos_complement(&[0])
    } else {
        w.alloc_bigint(sign == Sign::Minus, &digits)
    }
}

/// Compares two `BIGINT` values for exact equality.
unsafe fn bigint_eq(a: Value, b: Value) -> bool {
    let pa = a.as_ptr_unchecked();
    let pb = b.as_ptr_unchecked();
    if pa == pb {
        return true;
    }
    if pa.is_null() || pb.is_null() {
        return false;
    }
    let oa = unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(pa.cast())) };
    let ob = unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(pb.cast())) };
    #[allow(clippy::cast_possible_truncation)]
    let ca = unsafe { *oa.as_ref().limb_count() } as usize;
    #[allow(clippy::cast_possible_truncation)]
    let cb = unsafe { *ob.as_ref().limb_count() } as usize;
    if ca == cb {
        let la = unsafe { std::slice::from_raw_parts(BigIntObject::limbs_ptr_raw(pa), ca) };
        let lb = unsafe { std::slice::from_raw_parts(BigIntObject::limbs_ptr_raw(pb), cb) };
        return la == lb;
    }
    unsafe { bigint_to_num(a) == bigint_to_num(b) }
}

/// Extracts a signed `i128` from a `BIGINT` (or `INT`) [`Value`].
#[inline]
pub fn bigint_to_i128(val: Value) -> i128 {
    match val.type_id() {
        tag::INT => i128::from(val.as_int().unwrap_or(0)),
        tag::BIGINT => {
            let raw = val.as_ptr_unchecked();
            if raw.is_null() {
                return 0;
            }
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            #[allow(clippy::cast_possible_truncation)]
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { BigIntObject::limbs_ptr_raw(raw) };
            match count {
                0 => 0,
                1 => {
                    #[allow(clippy::cast_possible_wrap)]
                    let lo = unsafe { *limbs } as i64;
                    i128::from(lo)
                }
                _ => {
                    let lo = u128::from(unsafe { *limbs });
                    let hi = u128::from(unsafe { *limbs.add(1) });
                    #[allow(clippy::cast_possible_wrap)]
                    {
                        (lo | (hi << 64)) as i128
                    }
                }
            }
        }
        _ => 0,
    }
}

/// Allocates a `BigIntObject` from a signed 64-bit integer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_from_i64(worker: *mut OSWorker, n: i64, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let val = w.alloc_bigint_i128(i128::from(n));
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Evaluates a `BigInt` binary arithmetic/bitwise op:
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
    let a = unsafe { bigint_to_num(Value::from_parts(lhs_hdr, lhs_pay)) };
    let b = unsafe { bigint_to_num(Value::from_parts(rhs_hdr, rhs_pay)) };
    let zero = BigInt::from(0);
    let res = match op {
        0 => a + b,
        1 => a - b,
        2 => a * b,
        3 => {
            if b == zero {
                let msg = b"DivisionByZero";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            a / b
        }
        4 => {
            if b == zero {
                let msg = b"DivisionByZero";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            a % b
        }
        5 => a & b,
        6 => a | b,
        7 => a ^ b,
        8 => {
            if b.sign() == Sign::Minus {
                let msg = b"NegativeBitShift";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            let sh = usize::try_from(&b).unwrap_or(usize::MAX);
            a << sh
        }
        9 => {
            if b.sign() == Sign::Minus {
                let msg = b"NegativeBitShift";
                unsafe { baml_rt_panic(worker, msg.as_ptr(), msg.len()) };
                if !out.is_null() {
                    unsafe { *out = Value::NULL };
                }
                return;
            }
            let sh = usize::try_from(&b).unwrap_or(usize::MAX);
            a >> sh
        }
        _ => zero,
    };
    let val = alloc_num_bigint(w, &res);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Compares two `BigInt` values, returning `-1` (`lhs < rhs`), `0` (`==`), or `1` (`>`).
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_bigint_cmp(
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
) -> i64 {
    let a = unsafe { bigint_to_num(Value::from_parts(lhs_hdr, lhs_pay)) };
    let b = unsafe { bigint_to_num(Value::from_parts(rhs_hdr, rhs_pay)) };
    match a.cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// Negates a `BigInt` value (`-x`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_neg(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let v = -unsafe { bigint_to_num(Value::from_parts(hdr, pay)) };
    let res = alloc_num_bigint(w, &v);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Computes absolute value of a `BigInt` (`x.abs()`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_abs(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let v = unsafe { bigint_to_num(Value::from_parts(hdr, pay)) };
    let abs = if v.sign() == Sign::Minus { -v } else { v };
    let res = alloc_num_bigint(w, &abs);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Converts a `BigInt` to `int` (`i64`), throwing if outside `i64` range.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_to_int(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
) -> i64 {
    let w = unsafe { &mut *worker };
    let v = unsafe { bigint_to_num(Value::from_parts(hdr, pay)) };
    if let Ok(n) = i64::try_from(&v) {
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
    let buf = vec![0u8; n];
    let arc = ThinArc::<[u8]>::from(buf.as_slice());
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
    let arc = ThinArc::<[u8]>::from(buf.as_slice());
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
    let arc = ThinArc::<[u8]>::from(slice);
    let res = w.alloc_bytes_from_arc(arc);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Converts a BAML `string` (`SMOL_STRING | STRING | STRING_SLICE`) into a [`BytesObject`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_to_utf8(
    worker: *mut OSWorker,
    hdr: usize,
    pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = Value::from_parts(hdr, pay);
    // Copy into ThinArc<[u8]> BEFORE allocating the BytesObject shell so GC cannot move `val`.
    let arc = ThinArc::<[u8]>::from(unsafe { read_string_bytes(val).unwrap_or(&[]) });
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
    let Ok(valid_str) = std::str::from_utf8(bytes) else {
        w.throw_message("string.from_utf8: invalid UTF-8 sequence");
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let owned = valid_str.to_owned();
    let res = w.alloc_string(&owned);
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

// ============================================================================
// Extended Container, Bytes & Deep-Copy HeapOp Helpers (Design B2)
// ============================================================================

/// Throws `baml.errors.InvalidArgument { message }` if registered, falling back
/// to a string exception message when static metadata is absent (e.g. unit tests).
fn throw_invalid_argument(w: &mut OSWorker, msg: &str) {
    if let Some(cls) = crate::native_abi::lookup_class("baml", "errors.InvalidArgument") {
        let mark = w.root_mark();
        let msg_val = w.alloc_string(msg);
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
        w.set_exception(inst);
    } else {
        w.throw_message(msg);
    }
}

/// Resolves an insertion index in the closed range `[-len, len]`.
#[inline]
fn resolve_insert_index(len: usize, index: i64) -> Option<usize> {
    if index >= 0 {
        let idx = usize::try_from(index).ok()?;
        if idx <= len { Some(idx) } else { None }
    } else {
        #[allow(clippy::cast_possible_wrap)]
        let shifted = (len as i64).checked_add(index)?;
        let idx = usize::try_from(shifted).ok()?;
        if idx <= len { Some(idx) } else { None }
    }
}

/// Splits a BAML string into an `ArrayObject` of single-character strings.
pub unsafe fn string_chars(w: &mut OSWorker, val: Value) -> Value {
    let owned = unsafe { read_str(val).unwrap_or("") }.to_owned();
    let chars: Vec<char> = owned.chars().collect();
    let len = chars.len();
    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(len);
    let mut buf = [0u8; 4];
    for ch in chars {
        let sv = w.alloc_string(ch.encode_utf8(&mut buf));
        roots.push(w.push_root(sv));
    }
    let arr_val = w.alloc_array(len, None);
    if len > 0 {
        let arr_obj = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
        if let Some(st_ptr) = unsafe { (*arr_obj).ptr } {
            let dst =
                unsafe { ArrayStorageObject::data_ptr_raw(st_ptr.addr().as_ptr().cast::<u8>()) };
            for (i, &r_idx) in roots.iter().enumerate() {
                unsafe { (*dst.add(i)).store_pub(w.get_root(r_idx)) };
            }
            unsafe { publish_array_len_and_storage(arr_obj, len, Some(st_ptr)) };
        }
    }
    w.pop_roots_to(mark);
    arr_val
}

/// Allocates a new array of `len` elements, each holding `value`.
/// Zero or negative `len` returns an empty array.
pub unsafe fn array_filled(w: &mut OSWorker, len: i64, value: Value) -> Value {
    let Ok(n) = usize::try_from(len) else {
        return w.alloc_array(0, None);
    };
    if n == 0 {
        return w.alloc_array(0, None);
    }
    let mark = w.root_mark();
    let r_val = w.push_root(value);
    let arr_val = w.alloc_array(n, None);
    let cur_val = w.get_root(r_val);
    let arr_obj = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
    if let Some(st_ptr) = unsafe { (*arr_obj).ptr } {
        let dst = unsafe { ArrayStorageObject::data_ptr_raw(st_ptr.addr().as_ptr().cast::<u8>()) };
        for i in 0..n {
            unsafe { (*dst.add(i)).store_pub(cur_val) };
        }
        unsafe { publish_array_len_and_storage(arr_obj, n, Some(st_ptr)) };
    }
    w.pop_roots_to(mark);
    arr_val
}

/// Lock-serialized removal of the element at `index` (negative counts from end),
/// shifting later elements left by 1. Returns `Value::NULL` if out of bounds.
pub unsafe fn array_remove_at(w: &mut OSWorker, arr: Value, index: i64) -> Value {
    if arr.type_id() != tag::ARRAY {
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let storage = unsafe { (*obj).ptr };
    let Some(idx) = resolve_array_index(len, index) else {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    };
    let Some(st) = storage else {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    };

    let removed = unsafe {
        let data = ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>());
        let elem = (*data.add(idx)).get_relaxed();
        let new_len = len - 1;
        for i in idx..new_len {
            (*data.add(i)).store_pub((*data.add(i + 1)).get_relaxed());
        }
        publish_array_len_and_storage(obj, new_len, Some(st));
        unlock_container(obj);
        elem
    };
    w.pop_roots_to(mark);
    removed
}

/// Lock-serialized insertion of `item` at `index` in `[-len, len]`, returning
/// the new length. Throws `baml.errors.InvalidArgument` if `index` is out of range.
pub unsafe fn array_insert(w: &mut OSWorker, arr: Value, item: Value, index: i64) -> i64 {
    if arr.type_id() != tag::ARRAY {
        throw_invalid_argument(w, "Array.insert: expected array");
        return 0;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_item = w.push_root(item);

    loop {
        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let len = unsafe { (*obj).len as usize };
        let storage = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cap = storage.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        let Some(pos) = resolve_insert_index(len, index) else {
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            throw_invalid_argument(
                w,
                &format!("Array.insert: index {index} out of range for length {len}"),
            );
            return 0;
        };

        if len < cap
            && let Some(st) = storage
        {
            let v = w.get_root(r_item);
            let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                for i in (pos..len).rev() {
                    (*data.add(i + 1)).store_pub((*data.add(i)).get_relaxed());
                }
                (*data.add(pos)).store_pub(v);
                publish_array_len_and_storage(obj, len + 1, Some(st));
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            #[allow(clippy::cast_possible_wrap)]
            return (len + 1) as i64;
        }

        let desired_cap = if cap == 0 { 4 } else { cap.saturating_mul(2) };
        unsafe { unlock_container(obj) };

        let new_storage = w.alloc_array_storage(desired_cap);
        let r_new_storage = w.push_root(Value::from_ptr(
            tag::ARRAY_STORAGE,
            new_storage.addr().as_ptr().cast::<u8>(),
        ));

        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let cur_len = unsafe { (*obj).len as usize };
        let cur_storage = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cur_cap = cur_storage.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        let Some(cur_pos) = resolve_insert_index(cur_len, index) else {
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            throw_invalid_argument(
                w,
                &format!("Array.insert: index {index} out of range for length {cur_len}"),
            );
            return 0;
        };

        if cur_len < cur_cap
            && let Some(st) = cur_storage
        {
            let v = w.get_root(r_item);
            let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                for i in (cur_pos..cur_len).rev() {
                    (*data.add(i + 1)).store_pub((*data.add(i)).get_relaxed());
                }
                (*data.add(cur_pos)).store_pub(v);
                publish_array_len_and_storage(obj, cur_len + 1, Some(st));
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            #[allow(clippy::cast_possible_wrap)]
            return (cur_len + 1) as i64;
        }

        if cur_len < desired_cap {
            let prealloc_raw = w.get_root(r_new_storage).as_ptr_unchecked();
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            let v = w.get_root(r_item);
            unsafe {
                let dst = ArrayStorageObject::data_ptr_raw(prealloc_raw);
                if let Some(src_st) = cur_storage {
                    let src = ArrayStorageObject::data_ptr_raw(src_st.addr().as_ptr().cast::<u8>());
                    for i in 0..cur_pos {
                        (*dst.add(i)).store_pub((*src.add(i)).get_relaxed());
                    }
                    for i in cur_pos..cur_len {
                        (*dst.add(i + 1)).store_pub((*src.add(i)).get_relaxed());
                    }
                }
                (*dst.add(cur_pos)).store_pub(v);
                publish_array_len_and_storage(obj, cur_len + 1, Some(prealloc));
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            #[allow(clippy::cast_possible_wrap)]
            return (cur_len + 1) as i64;
        }

        unsafe { unlock_container(obj) };
        w.pop_roots_to(r_new_storage);
    }
}

/// Lock-serialized splice replacing `[start, start + count)` in `arr` with the
/// elements of `replace`. Throws `baml.errors.InvalidArgument` if `start` is
/// outside `[-len, len]` or if `count < 0`.
pub unsafe fn array_splice(w: &mut OSWorker, arr: Value, start: i64, count: i64, replace: Value) {
    if arr.type_id() != tag::ARRAY {
        throw_invalid_argument(w, "Array.splice: expected array");
        return;
    }
    if count < 0 {
        throw_invalid_argument(w, &format!("Array.splice: negative count {count}"));
        return;
    }
    let count_usize = usize::try_from(count).unwrap_or(usize::MAX);

    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    // Snapshot `replace` into rooted slots up front so `replace == arr` aliasing
    // and GC relocations during storage growth are both handled safely.
    let mut rep_roots = Vec::new();
    if replace.type_id() == tag::ARRAY && !replace.as_ptr_unchecked().is_null() {
        let rep_obj = replace.as_ptr_unchecked().cast::<ArrayObject>();
        let (rep_len, rep_storage) = unsafe { snapshot_array_len_and_storage(rep_obj) };
        if rep_len > 0
            && let Some(rep_st) = rep_storage
        {
            rep_roots.reserve(rep_len);
            let rep_data =
                unsafe { ArrayStorageObject::data_ptr_raw(rep_st.addr().as_ptr().cast::<u8>()) };
            for i in 0..rep_len {
                rep_roots.push(w.push_root(unsafe { (*rep_data.add(i)).get_relaxed() }));
            }
        }
    }
    let rep_len = rep_roots.len();

    loop {
        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let len = unsafe { (*obj).len as usize };
        let storage = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cap = storage.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        let Some(pos) = resolve_insert_index(len, start) else {
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            throw_invalid_argument(
                w,
                &format!("Array.splice: start {start} out of range for length {len}"),
            );
            return;
        };

        let del_count = count_usize.min(len - pos);
        let new_len = (len - del_count)
            .checked_add(rep_len)
            .expect("array length overflow");

        if new_len <= cap {
            if new_len == 0 {
                unsafe {
                    publish_array_len_and_storage(obj, 0, storage);
                    unlock_container(obj);
                }
                w.pop_roots_to(mark);
                return;
            }
            if let Some(st) = storage {
                let data =
                    unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
                let tail_start = pos + del_count;
                let tail_len = len - tail_start;
                let new_tail_start = pos + rep_len;
                unsafe {
                    if new_tail_start > tail_start {
                        for k in (0..tail_len).rev() {
                            (*data.add(new_tail_start + k))
                                .store_pub((*data.add(tail_start + k)).get_relaxed());
                        }
                    } else if new_tail_start < tail_start {
                        for k in 0..tail_len {
                            (*data.add(new_tail_start + k))
                                .store_pub((*data.add(tail_start + k)).get_relaxed());
                        }
                    }
                    for (j, &r_elem) in rep_roots.iter().enumerate() {
                        (*data.add(pos + j)).store_pub(w.get_root(r_elem));
                    }
                    publish_array_len_and_storage(obj, new_len, Some(st));
                    unlock_container(obj);
                }
                w.pop_roots_to(mark);
                return;
            }
        }

        let desired_cap = new_len.max(cap.saturating_mul(2)).max(4);
        unsafe { unlock_container(obj) };

        let new_storage = w.alloc_array_storage(desired_cap);
        let r_new_storage = w.push_root(Value::from_ptr(
            tag::ARRAY_STORAGE,
            new_storage.addr().as_ptr().cast::<u8>(),
        ));

        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let cur_len = unsafe { (*obj).len as usize };
        let cur_storage = unsafe { (*obj).ptr };

        let Some(cur_pos) = resolve_insert_index(cur_len, start) else {
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            throw_invalid_argument(
                w,
                &format!("Array.splice: start {start} out of range for length {cur_len}"),
            );
            return;
        };

        let cur_del = count_usize.min(cur_len - cur_pos);
        let cur_new_len = (cur_len - cur_del)
            .checked_add(rep_len)
            .expect("array length overflow");

        if cur_new_len <= desired_cap {
            let prealloc_raw = w.get_root(r_new_storage).as_ptr_unchecked();
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            unsafe {
                let dst = ArrayStorageObject::data_ptr_raw(prealloc_raw);
                if let Some(src_st) = cur_storage {
                    let src = ArrayStorageObject::data_ptr_raw(src_st.addr().as_ptr().cast::<u8>());
                    for i in 0..cur_pos {
                        (*dst.add(i)).store_pub((*src.add(i)).get_relaxed());
                    }
                    let tail_start = cur_pos + cur_del;
                    let new_tail_start = cur_pos + rep_len;
                    for k in 0..(cur_len - tail_start) {
                        (*dst.add(new_tail_start + k))
                            .store_pub((*src.add(tail_start + k)).get_relaxed());
                    }
                }
                for (j, &r_elem) in rep_roots.iter().enumerate() {
                    (*dst.add(cur_pos + j)).store_pub(w.get_root(r_elem));
                }
                publish_array_len_and_storage(obj, cur_new_len, Some(prealloc));
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        unsafe { unlock_container(obj) };
        w.pop_roots_to(r_new_storage);
    }
}

/// Lock-serialized clear of a `MapObject` (`len = 0, used = 0, entries = None, index = None`).
pub unsafe fn map_clear(w: &mut OSWorker, map: Value) {
    if map.type_id() != tag::MAP {
        return;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    unsafe {
        publish_map_backing(obj, None, None);
        (&*(&raw const (*obj).mask).cast::<AtomicU32>()).store(0, Ordering::Release);
        (&*(&raw const (*obj).used).cast::<AtomicU32>()).store(0, Ordering::Release);
        (&*(&raw const (*obj).len).cast::<AtomicU32>()).store(0, Ordering::Release);
        unlock_map_bump_version(obj);
    }
    w.pop_roots_to(mark);
}

/// Returns a flat `ArrayObject` `[key0, val0, key1, val1, ...]` of all live map
/// entries in insertion order, taken under a single consistent lock snapshot.
pub unsafe fn map_entries(w: &mut OSWorker, map: Value) -> Value {
    if map.type_id() != tag::MAP {
        return w.alloc_array(0, None);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = w.get_root(r_map).as_ptr_unchecked().cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let flat_len = len
            .checked_mul(2)
            .expect("map entries array length overflow");

        let out = w.alloc_array(flat_len, None);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len } as usize;
        let cur_flat = cur_len
            .checked_mul(2)
            .expect("map entries array length overflow");
        let dst_arr = w.get_root(r_out).as_ptr_unchecked().cast::<ArrayObject>();
        #[allow(clippy::cast_possible_truncation)]
        let dst_cap =
            unsafe { (*dst_arr).ptr }.map_or(0, |st| unsafe { *st.as_ref().capacity() } as usize);

        if cur_flat > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            if cur_len > 0
                && let Some(entries_ptr) = (*cur_map).entries
                && let Some(dst_st) = (*dst_arr).ptr
            {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let cap = *entries_ptr.as_ref().capacity() as usize;
                let limit = ((*cur_map).used as usize).min(cap);
                let records = MapEntriesObject::records_ptr_raw(entries_raw);
                let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
                let dst = ArrayStorageObject::data_ptr_raw(dst_st.addr().as_ptr().cast::<u8>());
                let mut written = 0usize;
                for i in 0..limit {
                    if written + 2 > dst_cap {
                        break;
                    }
                    if *hashes.add(i) != 0 {
                        let rec = &*records.add(i);
                        (*dst.add(written)).store_pub(rec.key.get_relaxed());
                        (*dst.add(written + 1)).store_pub(rec.value.get_relaxed());
                        written += 2;
                    }
                }
                publish_array_len_and_storage(dst_arr, written, Some(dst_st));
            }
            unlock_container(cur_map);
        }

        let res = w.get_root(r_out);
        w.pop_roots_to(mark);
        return res;
    }
}

/// Returns the `index`-th live `(key, value)` pair as a 2-tuple, or `Value::NULL`
/// if `index` is negative or past the end.
pub unsafe fn map_entry_at(w: &mut OSWorker, map: Value, index: i64) -> Value {
    if map.type_id() != tag::MAP || index < 0 {
        return Value::NULL;
    }
    let Ok(target) = usize::try_from(index) else {
        return Value::NULL;
    };
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    let found = unsafe {
        if let Some(entries_ptr) = (*obj).entries {
            let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let cap = *entries_ptr.as_ref().capacity() as usize;
            let limit = ((*obj).used as usize).min(cap);
            let records = MapEntriesObject::records_ptr_raw(entries_raw);
            let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
            let mut seen = 0usize;
            let mut hit = None;
            for i in 0..limit {
                if *hashes.add(i) != 0 {
                    if seen == target {
                        let rec = &*records.add(i);
                        hit = Some((rec.key.get_relaxed(), rec.value.get_relaxed()));
                        break;
                    }
                    seen += 1;
                }
            }
            hit
        } else {
            None
        }
    };
    unsafe { unlock_container(obj) };

    let res = if let Some((k, v)) = found {
        let rk = w.push_root(k);
        let rv = w.push_root(v);
        let pair = [w.get_root(rk), w.get_root(rv)];
        w.alloc_tuple(&pair)
    } else {
        Value::NULL
    };
    w.pop_roots_to(mark);
    res
}

/// Returns the existing value for `key` if present, or atomically inserts
/// `(key, default)` at the end and returns `default`.
pub unsafe fn map_get_or_insert(w: &mut OSWorker, map: Value, key: Value, default: Value) -> Value {
    if map.type_id() != tag::MAP {
        w.throw_message("TypeError: expected map for get_or_insert");
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let r_default = w.push_root(default);

    let hash = match unsafe { hash_value(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(err) => {
            w.pop_roots_to(mark);
            w.throw_message(&err);
            return Value::NULL;
        }
    };

    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let entries_opt = unsafe { (*obj).entries };

        let Some(entries_ptr) = entries_opt else {
            unsafe { unlock_container(obj) };
            let init_cap = 4usize;
            let new_entries = w.alloc_map_entries(init_cap);
            let r_entries = w.push_root(Value::from_ptr(
                tag::MAP_ENTRIES,
                new_entries.addr().as_ptr().cast::<u8>(),
            ));

            let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
            if unsafe { (*obj).entries.is_none() } {
                let ne_raw = w.get_root(r_entries).as_ptr_unchecked();
                let ne = unsafe {
                    ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(ne_raw.cast()))
                };
                unsafe {
                    map_install_rehashed_locked(obj, ne, None, init_cap);
                    unlock_map_bump_version(obj);
                }
            } else {
                unsafe { unlock_container(obj) };
            }
            w.pop_roots_to(r_entries);
            continue;
        };

        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;

        let cur_key = w.get_root(r_key);
        match unsafe { map_probe_locked(obj, cur_key, hash) } {
            Ok((existing_idx, _bucket)) => {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                let existing = unsafe {
                    let rec = &*MapEntriesObject::records_ptr_raw(entries_raw).add(existing_idx);
                    let v = rec.value.get_relaxed();
                    unlock_container(obj);
                    v
                };
                w.pop_roots_to(mark);
                return existing;
            }
            Err(bucket_opt) => {
                let used = unsafe { (*obj).used } as usize;
                let live = unsafe { (*obj).len } as usize;
                let index_opt = unsafe { (*obj).index };
                #[allow(clippy::cast_possible_truncation)]
                let needs_rehash = match index_opt {
                    Some(idx_ptr) => {
                        let slot_count = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
                        used >= cap || (used + 1) * 10 > slot_count * 7
                    }
                    None => used >= cap,
                };

                if needs_rehash {
                    let next_cap = if live * 2 >= cap {
                        cap.saturating_mul(2).max(4)
                    } else {
                        cap.max(4)
                    };
                    unsafe { unlock_container(obj) };

                    if next_cap > (i32::MAX as usize) {
                        w.pop_roots_to(mark);
                        w.throw_message("MapCapacityExceeded: map exceeds maximum entry count");
                        return Value::NULL;
                    }

                    let new_entries = w.alloc_map_entries(next_cap);
                    let r_entries = w.push_root(Value::from_ptr(
                        tag::MAP_ENTRIES,
                        new_entries.addr().as_ptr().cast::<u8>(),
                    ));
                    let r_index = if next_cap > SMALL_MAP_MAX_CAP {
                        let new_index = w.alloc_map_index((next_cap * 2).next_power_of_two());
                        Some(w.push_root(Value::from_ptr(
                            tag::MAP_INDEX,
                            new_index.addr().as_ptr().cast::<u8>(),
                        )))
                    } else {
                        None
                    };

                    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
                    let cur_used = unsafe { (*obj).used } as usize;
                    let cur_live = unsafe { (*obj).len } as usize;
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { (*obj).entries }
                        .map_or(0, |e| unsafe { *e.as_ref().capacity() } as usize);
                    #[allow(clippy::cast_possible_truncation)]
                    let still_needs_rehash = match unsafe { (*obj).index } {
                        Some(idx_ptr) => {
                            let sc = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
                            cur_used >= cur_cap || (cur_used + 1) * 10 > sc * 7
                        }
                        None => cur_used >= cur_cap,
                    };

                    if still_needs_rehash && cur_live < next_cap {
                        let ne_raw = w.get_root(r_entries).as_ptr_unchecked();
                        let ne = unsafe {
                            ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                                ne_raw.cast(),
                            ))
                        };
                        let ni = r_index.map(|ri| {
                            let ni_raw = w.get_root(ri).as_ptr_unchecked();
                            unsafe {
                                ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(
                                    ni_raw.cast(),
                                ))
                            }
                        });
                        unsafe {
                            map_install_rehashed_locked(obj, ne, ni, next_cap);
                            unlock_map_bump_version(obj);
                        }
                    } else {
                        unsafe { unlock_container(obj) };
                    }
                    w.pop_roots_to(r_entries);
                    continue;
                }

                let Ok(used_u32) = u32::try_from(used) else {
                    unsafe { unlock_container(obj) };
                    w.pop_roots_to(mark);
                    w.throw_message("MapCapacityExceeded: map entry index exceeds u32");
                    return Value::NULL;
                };
                let cur_val = w.get_root(r_default);
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                unsafe {
                    let rec = &*MapEntriesObject::records_ptr_raw(entries_raw).add(used);
                    let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
                    rec.key.store_pub(cur_key);
                    rec.value.store_pub(cur_val);
                    (&*hashes.add(used).cast::<AtomicU32>()).store(hash, Ordering::Release);
                    if let (Some(idx_ptr), Some(bucket)) = (index_opt, bucket_opt) {
                        fence(Ordering::Release);
                        let slots =
                            MapIndexObject::slots_ptr_raw(idx_ptr.addr().as_ptr().cast::<u8>());
                        (&*slots.add(bucket).cast::<AtomicU64>())
                            .store(pack_map_slot(hash, used_u32), Ordering::Release);
                    }
                    (&*(&raw const (*obj).used).cast::<AtomicU32>())
                        .store(used_u32 + 1, Ordering::Release);
                    #[allow(clippy::cast_possible_truncation)]
                    (&*(&raw const (*obj).len).cast::<AtomicU32>())
                        .store((live + 1) as u32, Ordering::Release);
                    unlock_map_bump_version(obj);
                }
                w.pop_roots_to(mark);
                return cur_val;
            }
        }
    }
}

/// Lock-serialized ascending in-place sort of a [`BytesObject`] (`uint8array.sort()`).
pub unsafe fn bytes_sort(w: &mut OSWorker, bytes_val: Value) {
    if bytes_val.type_id() != tag::BYTES || bytes_val.as_ptr_unchecked().is_null() {
        return;
    }
    let mark = w.root_mark();
    let r_bytes = w.push_root(bytes_val);

    let obj = unsafe { lock_container_rooted::<BytesObject>(w, r_bytes) };
    let mut old_arc: Option<ThinArc<[u8]>> = None;
    let obj_mut = unsafe { &mut *obj };
    if let Some(unique_slice) = obj_mut.as_mut_slice_unique() {
        unique_slice.sort_unstable();
    } else {
        let mut owned = obj_mut.as_slice().to_vec();
        owned.sort_unstable();
        let new_arc = ThinArc::<[u8]>::from(owned.as_slice());
        old_arc = obj_mut.text.replace(new_arc);
    }
    unsafe { unlock_container(obj) };
    drop(old_arc);
    w.pop_roots_to(mark);
}

/// Deep-copies `val`, cloning nested `Array`, `Map`, `Instance`, `Tuple`, and
/// `Bytes` objects recursively while preserving sharing and cycles across GC.
pub unsafe fn deep_copy(w: &mut OSWorker, val: Value) -> Value {
    let mark = w.root_mark();
    let mut visited: Vec<(usize, usize)> = Vec::new();
    let cloned = unsafe { deep_copy_rec(w, val, &mut visited) };
    let r_res = w.push_root(cloned);
    let res = w.get_root(r_res);
    w.pop_roots_to(mark);
    res
}

fn deep_copy_find_visited(w: &OSWorker, visited: &[(usize, usize)], val: Value) -> Option<Value> {
    let tid = val.type_id();
    let pay = val.raw_payload();
    for &(r_src, r_dst) in visited {
        let src = w.get_root(r_src);
        if src.type_id() == tid && src.raw_payload() == pay {
            return Some(w.get_root(r_dst));
        }
    }
    None
}

unsafe fn deep_copy_rec(w: &mut OSWorker, val: Value, visited: &mut Vec<(usize, usize)>) -> Value {
    match val.type_id() {
        tag::ARRAY => {
            if val.as_ptr_unchecked().is_null() {
                return val;
            }
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let obj = val.as_ptr_unchecked().cast::<ArrayObject>();
            let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
            let elem_ty = unsafe { (*obj).ty };

            let dst = w.alloc_array(len, elem_ty);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            let mut i = 0usize;
            loop {
                let cur_src = w.get_root(r_src).as_ptr_unchecked().cast::<ArrayObject>();
                let (cur_len, storage) = unsafe { snapshot_array_len_and_storage(cur_src) };
                let Some(st) = storage else {
                    break;
                };
                if i >= cur_len {
                    break;
                }
                let data =
                    unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                let cloned_elem = unsafe { deep_copy_rec(w, elem, visited) };
                let cur_dst = w.get_root(r_dst);
                unsafe { array_push(w, cur_dst, cloned_elem) };
                i += 1;
            }
            w.get_root(r_dst)
        }
        tag::MAP => {
            if val.as_ptr_unchecked().is_null() {
                return val;
            }
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let obj = val.as_ptr_unchecked().cast::<MapObject>();
            let len =
                unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            let key_ty = unsafe { (*obj).key_ty };
            let val_ty = unsafe { (*obj).value_ty };

            let dst = w.alloc_map(len, key_ty, val_ty);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            // Snapshot live `(key, value)` pairs under lock before recursing.
            let mut raw_pairs: Vec<(Value, Value)> = Vec::with_capacity(len);
            let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_src) };
            unsafe {
                if let Some(entries_ptr) = (*cur_map).entries {
                    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                    #[allow(clippy::cast_possible_truncation)]
                    let cap = *entries_ptr.as_ref().capacity() as usize;
                    let limit = ((*cur_map).used as usize).min(cap);
                    let records = MapEntriesObject::records_ptr_raw(entries_raw);
                    let hashes = MapEntriesObject::hashes_ptr_raw(entries_raw, cap);
                    for i in 0..limit {
                        if *hashes.add(i) != 0 {
                            let rec = &*records.add(i);
                            raw_pairs.push((rec.key.get_relaxed(), rec.value.get_relaxed()));
                        }
                    }
                }
                unlock_container(cur_map);
            }

            let mut rooted_pairs = Vec::with_capacity(raw_pairs.len());
            for (k, v) in raw_pairs {
                rooted_pairs.push((w.push_root(k), w.push_root(v)));
            }
            for (rk, rv) in rooted_pairs {
                let ck = unsafe { deep_copy_rec(w, w.get_root(rk), visited) };
                let r_ck = w.push_root(ck);
                let cv = unsafe { deep_copy_rec(w, w.get_root(rv), visited) };
                let cur_dst = w.get_root(r_dst);
                let cur_ck = w.get_root(r_ck);
                unsafe { map_set(w, cur_dst, cur_ck, cv) };
            }
            w.get_root(r_dst)
        }
        tag::INSTANCE => {
            if val.as_ptr_unchecked().is_null() {
                return val;
            }
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let raw = val.as_ptr_unchecked();
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls.as_ref() };
            let type_args = usize::from(*cls_ref.type_args());
            let field_count = usize::from(*cls_ref.field_count());

            let dst = unsafe { w.alloc_instance(cls) };
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            // Copy generic type_arg slots verbatim.
            let src_raw = w.get_root(r_src).as_ptr_unchecked();
            let dst_raw = w.get_root(r_dst).as_ptr_unchecked();
            let src_slots = unsafe { InstanceObject::slots_ptr_raw(src_raw) };
            let dst_slots = unsafe { InstanceObject::slots_ptr_raw(dst_raw) };
            for i in 0..type_args {
                unsafe {
                    (*dst_slots.add(i)).store_pub((*src_slots.add(i)).get_relaxed());
                }
            }

            // Deep-copy field slots (reloading relocated pointers on every step).
            for i in 0..field_count {
                let cur_src_raw = w.get_root(r_src).as_ptr_unchecked();
                let field_val = unsafe {
                    (*InstanceObject::slots_ptr_raw(cur_src_raw).add(type_args + i)).get_relaxed()
                };
                let cloned_field = unsafe { deep_copy_rec(w, field_val, visited) };
                let cur_dst_raw = w.get_root(r_dst).as_ptr_unchecked();
                unsafe {
                    (*InstanceObject::slots_ptr_raw(cur_dst_raw).add(type_args + i))
                        .store_pub(cloned_field);
                }
            }
            w.get_root(r_dst)
        }
        tag::TUPLE => {
            if val.as_ptr_unchecked().is_null() {
                return val;
            }
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let raw = val.as_ptr_unchecked();
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;

            let placeholders = vec![Value::NULL; len];
            let dst = w.alloc_tuple(&placeholders);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            for i in 0..len {
                let cur_src_raw = w.get_root(r_src).as_ptr_unchecked();
                let src_slot = unsafe { TupleObject::data_ptr_raw(cur_src_raw).add(i) };
                let slot_ty = unsafe { (*src_slot).ty };
                let elem = unsafe { atomic_load_value_relaxed(&raw const (*src_slot).value) };
                let cloned_elem = unsafe { deep_copy_rec(w, elem, visited) };
                let cur_dst_raw = w.get_root(r_dst).as_ptr_unchecked();
                let dst_slot = unsafe { TupleObject::data_ptr_raw(cur_dst_raw).add(i) };
                unsafe {
                    (*dst_slot).ty = slot_ty;
                    (*dst_slot).value = cloned_elem;
                }
            }
            w.get_root(r_dst)
        }
        tag::BYTES => {
            if val.as_ptr_unchecked().is_null() {
                return val;
            }
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let owned = unsafe { read_bytes_slice(val).unwrap_or(&[]) }.to_vec();
            let dst = w.alloc_bytes(&owned);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));
            w.get_root(r_dst)
        }
        // Primitives, immutable strings/bigints/enums/types, closures, futures, and
        // native `rust class` handles are shared directly.
        _ => val,
    }
}

/// Splits a BAML string into an array of single-character strings into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_chars(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    out: *mut Value,
) {
    let res = unsafe { string_chars(&mut *worker, Value::from_parts(val_hdr, val_pay)) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Allocates an array of `len` copies of `val` into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_filled(
    worker: *mut OSWorker,
    len: i64,
    val_hdr: usize,
    val_pay: usize,
    out: *mut Value,
) {
    let res = unsafe { array_filled(&mut *worker, len, Value::from_parts(val_hdr, val_pay)) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Removes and returns the element at `index` (or `null` if OOB) into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_remove_at(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    index: i64,
    out: *mut Value,
) {
    let res = unsafe { array_remove_at(&mut *worker, Value::from_parts(arr_hdr, arr_pay), index) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Inserts `item` at `index` in `arr`, returning the new length (or throwing
/// `baml.errors.InvalidArgument` if `index` is out of range).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_insert(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    item_hdr: usize,
    item_pay: usize,
    index: i64,
) -> i64 {
    unsafe {
        array_insert(
            &mut *worker,
            Value::from_parts(arr_hdr, arr_pay),
            Value::from_parts(item_hdr, item_pay),
            index,
        )
    }
}

/// Replaces `[start, start + count)` in `arr` with `replace` (throwing
/// `baml.errors.InvalidArgument` if `start` is out of range or `count < 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_splice(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    start: i64,
    count: i64,
    replace_hdr: usize,
    replace_pay: usize,
) {
    unsafe {
        array_splice(
            &mut *worker,
            Value::from_parts(arr_hdr, arr_pay),
            start,
            count,
            Value::from_parts(replace_hdr, replace_pay),
        );
    }
}

/// Clears all entries from a `MapObject` (`len = 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_clear(worker: *mut OSWorker, map_hdr: usize, map_pay: usize) {
    unsafe { map_clear(&mut *worker, Value::from_parts(map_hdr, map_pay)) };
}

/// Writes a flat `[key0, val0, key1, val1, ...]` array snapshot of `map` to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_entries(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    out: *mut Value,
) {
    let res = unsafe { map_entries(&mut *worker, Value::from_parts(map_hdr, map_pay)) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Writes the `index`-th `(key, value)` tuple (or `null` past the end) to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_entry_at(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    index: i64,
    out: *mut Value,
) {
    let res = unsafe { map_entry_at(&mut *worker, Value::from_parts(map_hdr, map_pay), index) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Returns existing value for `key` in `map`, or inserts `default` and returns it into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_or_insert(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    key_hdr: usize,
    key_pay: usize,
    default_hdr: usize,
    default_pay: usize,
    out: *mut Value,
) {
    let res = unsafe {
        map_get_or_insert(
            &mut *worker,
            Value::from_parts(map_hdr, map_pay),
            Value::from_parts(key_hdr, key_pay),
            Value::from_parts(default_hdr, default_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Sorts a [`BytesObject`] (`uint8array`) in place, ascending.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_sort(
    worker: *mut OSWorker,
    bytes_hdr: usize,
    bytes_pay: usize,
) {
    unsafe { bytes_sort(&mut *worker, Value::from_parts(bytes_hdr, bytes_pay)) };
}

/// Deep-copies `val` (preserving sharing and cycles) into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_deep_copy(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    out: *mut Value,
) {
    let res = unsafe { deep_copy(&mut *worker, Value::from_parts(val_hdr, val_pay)) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Returns `1` iff `arr` is empty or its first element is a primitive sortable
/// domain (`int`, `float`, `bigint`, or `string`), `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_is_primitive(arr_hdr: usize, arr_pay: usize) -> u64 {
    let val = Value::from_parts(arr_hdr, arr_pay);
    if val.type_id() != tag::ARRAY {
        return 0;
    }
    let obj = val.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(obj) };
    if len == 0 {
        return 1;
    }
    let Some(st) = storage else {
        return 1;
    };
    let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
    let elem = unsafe { (*data).get_relaxed() };
    let is_prim = matches!(
        elem.type_id(),
        tag::INT | tag::FLOAT | tag::STRING | tag::SMOL_STRING | tag::STRING_SLICE | tag::BIGINT
    );
    u64::from(is_prim)
}
