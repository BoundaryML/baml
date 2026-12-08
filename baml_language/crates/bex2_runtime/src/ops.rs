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

use baml_type::{Literal, RealizedTy, TyTemplate};
use bex2_abi::{
    OSWorker, TAG_OBJ_GENERIC, TAG_OBJ_TYPE, TrampolineFn, array_storage_data_ptr,
    bigint_limbs_ptr, enum_variant_to_value, fnv1a_32, instance_slots_ptr, lookup_class_eq,
    lookup_class_hash, lookup_class_to_string, map_entries_hashes_ptr_raw, map_entries_records_ptr,
    map_index_slots_ptr, smol_string_as_str, string_object_as_str, string_slice_as_str,
    tuple_data_ptr, value_as_raw_ptr, value_from_parts, value_layout, value_raw_payload,
    value_to_parts,
};
use bex2_heap::ImmediateValue;
use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, BigIntObject, BoundMethodObject, BytesObject, CellObject,
    ClassObject, ClosureObject, EnumObject, EnumVariantObject, FutureObject, HostClosureObject,
    ImplRuleObject, InstanceObject, InterfaceObject, MapEntriesObject, MapIndexObject, MapObject,
    Object, ObjectHeaderFlags, ObjectLayout, RealizedFunctionObject, RustInstanceObject,
    SmolStringObject, StringObject, StringSliceObject, ThinArc, ThinPtr, TupleObject,
    TypeAliasObject, TypeHead, TypeObject, Value, atomic_load_u128_relaxed, try_lock_object,
    unlock_object,
};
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
        let obj = value_as_raw_ptr(worker.get_root(root_idx));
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
) -> (usize, ThinPtr<ArrayStorageObject>) {
    unsafe { bex2_scheduler::snapshot_array_len_and_storage(arr) }
}

/// Publishes `(len, storage)` to a locked `ArrayObject` in ONE 128-bit
/// publication-safe store and dirties `arr`'s card for generational GC.
#[inline]
unsafe fn publish_array_len_and_storage(
    w: &OSWorker,
    arr: *mut ArrayObject,
    len: usize,
    storage: ThinPtr<ArrayStorageObject>,
) {
    unsafe {
        w.heap()
            .publish_array_len_and_storage(w.no_gc(), arr, len, storage);
    }
}

/// Atomically snapshots `(entries, index)` from `MapObject` in ONE 128-bit load + Acquire fence.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub(crate) unsafe fn snapshot_map_backing(
    map: *const MapObject,
) -> (ThinPtr<MapEntriesObject>, Option<ThinPtr<MapIndexObject>>) {
    let packed = unsafe { atomic_load_u128_relaxed((&raw const (*map).entries).cast::<u128>()) };
    fence(Ordering::Acquire);
    let entries_addr = packed as u64 as usize;
    let index_addr = (packed >> 64) as u64 as usize;
    let entries = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(entries_addr as *mut ())) };
    let index = NonNull::new(index_addr as *mut ()).map(|nn| unsafe { ThinPtr::from_addr(nn) });
    (entries, index)
}

/// Atomically publishes `(entries, index)` to a locked `MapObject` in ONE 128-bit store
/// and dirties `map`'s card for generational GC.
#[inline]
unsafe fn publish_map_backing(
    w: &OSWorker,
    map: *mut MapObject,
    entries: ThinPtr<MapEntriesObject>,
    index: Option<ThinPtr<MapIndexObject>>,
) {
    unsafe {
        w.heap().publish_map_backing(w.no_gc(), map, entries, index);
    }
}

/// Reads a `BytesObject`'s byte slice (`&[]` when empty).
#[inline]
pub unsafe fn read_bytes_slice<'a>(val: Value) -> Option<&'a [u8]> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Bytes) {
        return None;
    }
    let b = unsafe { &*value_as_raw_ptr(val).cast::<BytesObject>() };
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
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return fnv1a_32(&[]);
    };
    let ptr = value_as_raw_ptr(val);
    match layout {
        ObjectLayout::SmolString => {
            let s = unsafe { &*ptr.cast::<SmolStringObject>() };
            fnv1a_32(smol_string_as_str(s).as_bytes())
        }
        ObjectLayout::String => {
            let s = unsafe { &*ptr.cast::<StringObject>() };
            let cached = s.hash.get();
            if cached != 0 {
                cached
            } else {
                let h = fnv1a_32(string_object_as_str(s).as_bytes());
                s.hash.set(h);
                h
            }
        }
        ObjectLayout::StringSlice => {
            let s = unsafe { &*ptr.cast::<StringSliceObject>() };
            let cached = s.hash.get();
            if cached != 0 {
                cached
            } else {
                let h = fnv1a_32(string_slice_as_str(s).as_bytes());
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

/// Global counter for lazily assigned GC-stable 64-bit object identity hashes
/// (`RustInstanceObject::identity_id`, `ClosureObject::identity_id`).
static NEXT_OBJ_IDENTITY_ID: AtomicU64 = AtomicU64::new(1);

/// Global counter for lazily assigned GC-stable 32-bit identity hashes
/// (`FutureObject::identity_id`).
static NEXT_OBJ_IDENTITY_ID_U32: AtomicU32 = AtomicU32::new(1);

/// Returns a stable non-zero 64-bit identity ID for `slot`, lazily assigning one
/// via CAS on first access so concurrent readers always observe the same ID.
#[inline]
fn lazy_identity_id(slot: &AtomicU64) -> u64 {
    let existing = slot.load(Ordering::Relaxed);
    if existing != 0 {
        return existing;
    }
    let fresh = NEXT_OBJ_IDENTITY_ID.fetch_add(1, Ordering::Relaxed);
    match slot.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(winner) => winner,
    }
}

/// Returns a stable non-zero 32-bit identity ID for `slot`, lazily assigning one
/// via CAS on first access so concurrent readers always observe the same ID.
#[inline]
fn lazy_identity_id_u32(slot: &AtomicU32) -> u32 {
    let existing = slot.load(Ordering::Relaxed);
    if existing != 0 {
        return existing;
    }
    let mut fresh = NEXT_OBJ_IDENTITY_ID_U32.fetch_add(1, Ordering::Relaxed);
    if fresh == 0 {
        fresh = NEXT_OBJ_IDENTITY_ID_U32.fetch_add(1, Ordering::Relaxed);
    }
    match slot.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(winner) => winner,
    }
}

/// Deterministic 64-bit hash of a [`RealizedTy<TypeHead>`] via canonical
/// `baml_type::normalize::normalize`, so equivalent types (`int | string` vs
/// `string | int`, aliases vs targets) produce identical hashes.
fn hash_canonical_ty(w: &OSWorker, ty: &RealizedTy<TypeHead>) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let normal = baml_type::normalize::normalize(ty.as_ty(), &ctx);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    normal.hash(&mut hasher);
    hasher.finish()
}

/// Returns the method index of `"hash"` on `baml.ops.Equals`, if present.
#[inline]
fn find_equals_hash_method_idx(equals_iface: Option<ThinPtr<InterfaceObject>>) -> Option<usize> {
    let iface_ptr = equals_iface?;
    let iface_ref = unsafe { iface_ptr.as_ref() };
    iface_ref.methods().iter().position(|m| &*m.name == "hash")
}

/// Hashes an immediate primitive receiver (for `BoundMethod`), returning `None`
/// for heap-allocated receivers (whose equality is pointer identity).
#[inline]
fn immediate_value_hash_u64(val: Value) -> Option<u64> {
    if val.is_null() {
        return Some(0x517c_c1b7_2722_0a95);
    }
    if let Some(b) = val.as_boolean() {
        return Some(if b {
            0x9e37_79b9_7f4a_7c15
        } else {
            0xbf58_476d_1ce4_e5b9
        });
    }
    if let Some(i) = val.as_int() {
        return Some(splitmix64(i.cast_unsigned()));
    }
    if let Some(f) = val.as_float() {
        let canonical = if f == 0.0 {
            0.0f64.to_bits()
        } else if f.is_nan() {
            f64::NAN.to_bits()
        } else {
            f.to_bits()
        };
        return Some(splitmix64(canonical));
    }
    None
}

/// Computes a GC-stable non-zero 32-bit hash for any BAML [`Value`].
///
/// Supports every BAML runtime value: primitives, strings, bigints, enum variants,
/// bytes, tuples, arrays, order-independent maps, class instances and Rust instances
/// (honoring custom `baml.ops.Equals.hash` hooks via `DefaultHasher`, or structural /
/// identity-based hashing by default), `reflect.Type` (canonical normalized form),
/// `Future`s, and all callables (`RawFunction`, `RealizedFunction`, `BoundMethod`,
/// `Closure`, `HostClosure`). Panics/errors only on cyclic container/instance graphs.
///
/// May invoke compiled BAML `Equals.hash` hooks and allocate/trigger GC; callers must
/// keep all live heap values rooted across the call and check `w.has_exception()`.
pub unsafe fn hash_value(w: &mut OSWorker, val: Value) -> Result<u32, String> {
    let mut active = Vec::new();
    unsafe { hash_value_depth(w, val, &mut active, 0) }
}

unsafe fn hash_value_depth(
    w: &mut OSWorker,
    val: Value,
    active: &mut Vec<usize>,
    depth: usize,
) -> Result<u32, String> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err("TypeError: maximum recursion depth exceeded while hashing key".to_string());
    }
    if val.is_null() {
        return Ok(fold_hash_u32(0x517c_c1b7_2722_0a95));
    }
    if let Some(b) = val.as_boolean() {
        return Ok(fold_hash_u32(if b {
            0x9e37_79b9_7f4a_7c15
        } else {
            0xbf58_476d_1ce4_e5b9
        }));
    }
    if let Some(i) = val.as_int() {
        return Ok(fold_hash_u32(splitmix64(i.cast_unsigned())));
    }
    if let Some(f) = val.as_float() {
        let canonical = if f == 0.0 {
            0.0f64.to_bits()
        } else if f.is_nan() {
            f64::NAN.to_bits()
        } else {
            f.to_bits()
        };
        return Ok(fold_hash_u32(splitmix64(canonical)));
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return Err(format!(
            "TypeError: value with tag {:?} is not hashable",
            val.header().type_tag()
        ));
    };
    match layout {
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => {
            Ok(unsafe { string_hash_u32(val) })
        }
        ObjectLayout::BigInt => {
            let raw = value_as_raw_ptr(val);
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            #[allow(clippy::cast_possible_truncation)]
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
            let mut acc: u64 = 0x243f_6a88_85a3_08d3 ^ (count as u64);
            for &limb in limbs {
                acc = splitmix64(acc.rotate_left(17) ^ limb);
            }
            Ok(fold_hash_u32(acc))
        }
        ObjectLayout::EnumVariant => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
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
        ObjectLayout::Bytes => {
            let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
            Ok(fold_hash_u32(splitmix64(
                u64::from(fnv1a_32(bytes)) ^ (bytes.len() as u64),
            )))
        }
        ObjectLayout::Tuple => {
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let mark = w.root_mark();
            let r_tup = w.push_root(val);
            let mut acc: u64 = 0x9e37_79b9_7f4a_7c15 ^ (len as u64);
            for i in 0..len {
                let cur_raw = value_as_raw_ptr(w.get_root(r_tup));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                let eh = match unsafe { hash_value_depth(w, elem, active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
                if w.has_exception() {
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                acc = splitmix64(acc.rotate_left(13) ^ eh);
            }
            w.pop_roots_to(mark);
            Ok(fold_hash_u32(acc))
        }
        ObjectLayout::Instance => {
            let cur_payload = value_raw_payload(val);
            if active
                .iter()
                .any(|&r| value_raw_payload(w.get_root(r)) == cur_payload)
            {
                return Err("TypeError: cannot hash a cyclic instance".to_string());
            }
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls.as_ref() };

            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            active.push(r_inst);

            if let Some(hash_fn) = unsafe { lookup_class_hash(cls_ref) } {
                let hasher = unsafe { new_default_hasher_via_class(w) };
                if w.has_exception() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                if hasher.is_null() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(
                        "TypeError: DefaultHasher unavailable for custom Hash hook".to_string()
                    );
                }
                let r_hasher = w.push_root(hasher);
                let (vh, vp) = value_to_parts(w.get_root(r_inst));
                let (sh, sp) = value_to_parts(w.get_root(r_hasher));
                let mut out = Value::NULL;
                let w_ptr = ptr::from_mut(w).cast::<c_void>();
                unsafe { hash_fn(w_ptr, vh, vp, sh, sp, &raw mut out) };
                if w.has_exception() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                let finish_val =
                    unsafe { finish_default_hasher_via_class(w, w.get_root(r_hasher)) };
                active.pop();
                w.pop_roots_to(mark);
                if w.has_exception() {
                    return Ok(1);
                }
                let h = finish_val.as_int().unwrap_or(0).cast_unsigned();
                return Ok(fold_hash_u32(splitmix64(h)));
            }

            let tag_raw = cls_ref.type_tag().raw();
            let cls_seed = if tag_raw != 0 {
                tag_raw
            } else {
                u64::from(fnv1a_32(cls_ref.name().as_bytes()))
            };
            let type_args = usize::from(*cls_ref.type_args());
            let field_count = usize::from(*cls_ref.field_count());
            let mut acc: u64 = splitmix64(0x6c62_272e_07bb_0142 ^ cls_seed ^ (field_count as u64));
            for i in 0..field_count {
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                let field_val =
                    unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                let fh = match unsafe { hash_value_depth(w, field_val, active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
                if w.has_exception() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                acc = splitmix64(acc.rotate_left(13) ^ fh);
            }
            active.pop();
            w.pop_roots_to(mark);
            Ok(fold_hash_u32(acc))
        }
        ObjectLayout::Cell => {
            let cur_payload = value_raw_payload(val);
            if active
                .iter()
                .any(|&r| value_raw_payload(w.get_root(r)) == cur_payload)
            {
                return Err("TypeError: cannot hash a cyclic cell".to_string());
            }
            let mark = w.root_mark();
            let r_cell = w.push_root(val);
            active.push(r_cell);
            let cell = value_as_raw_ptr(val).cast::<CellObject>();
            let inner = unsafe { (*cell).value.get_relaxed() };
            let res = unsafe { hash_value_depth(w, inner, active, depth + 1) };
            active.pop();
            w.pop_roots_to(mark);
            res
        }
        ObjectLayout::Array => {
            let cur_payload = value_raw_payload(val);
            if active
                .iter()
                .any(|&r| value_raw_payload(w.get_root(r)) == cur_payload)
            {
                return Err("TypeError: cannot hash a cyclic array".to_string());
            }
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            active.push(r_arr);
            let arr_ptr = value_as_raw_ptr(val).cast::<ArrayObject>();
            let (len, _) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
            let mut acc: u64 = 0x517c_c1b7_2722_0a95 ^ (len as u64);
            for i in 0..len {
                let cur_arr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                if i >= cur_len {
                    break;
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                let eh = match unsafe { hash_value_depth(w, elem, active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
                if w.has_exception() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                acc = splitmix64(acc.rotate_left(13) ^ eh);
            }
            active.pop();
            w.pop_roots_to(mark);
            Ok(fold_hash_u32(acc))
        }
        ObjectLayout::Map => {
            let cur_payload = value_raw_payload(val);
            if active
                .iter()
                .any(|&r| value_raw_payload(w.get_root(r)) == cur_payload)
            {
                return Err("TypeError: cannot hash a cyclic map".to_string());
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);

            let mut entry_roots: Vec<(usize, usize)> = Vec::new();
            let cur_map = value_as_raw_ptr(val).cast::<MapObject>();
            let (entries_ptr, _) = unsafe { snapshot_map_backing(cur_map) };
            let used = unsafe {
                (&*(&raw const (*cur_map).used).cast::<AtomicU32>()).load(Ordering::Acquire)
            } as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            if cap > 0 && used > 0 {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                let limit = used.min(cap);
                let records = unsafe { map_entries_records_ptr(entries_raw) };
                let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };
                for i in 0..limit {
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec = unsafe { &*records.add(i) };
                    let rk = w.push_root(rec.key.get_relaxed());
                    let rv = w.push_root(rec.value.get_relaxed());
                    entry_roots.push((rk, rv));
                }
            }

            // Order-independent accumulation: mix each `(k_hash, v_hash)` independently
            // and combine commutatively so equal maps in any insertion order match.
            let mut sum_acc: u64 = 0;
            let mut xor_acc: u64 = 0;
            let count = entry_roots.len() as u64;
            for (rk, rv) in entry_roots {
                let kh = match unsafe { hash_value_depth(w, w.get_root(rk), active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
                if w.has_exception() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                let vh = match unsafe { hash_value_depth(w, w.get_root(rv), active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
                if w.has_exception() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                let entry_mix =
                    splitmix64(kh.rotate_left(19) ^ splitmix64(vh ^ 0x9e37_79b9_7f4a_7c15));
                sum_acc = sum_acc.wrapping_add(entry_mix);
                xor_acc ^= entry_mix;
            }
            active.pop();
            w.pop_roots_to(mark);
            Ok(fold_hash_u32(splitmix64(
                0x243f_6a88_85a3_08d3 ^ count ^ sum_acc.rotate_left(7) ^ xor_acc,
            )))
        }
        ObjectLayout::RustInstance => {
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let ri_ref = unsafe { ri.as_ref() };
            let cls = *ri_ref.class();
            let cls_ref = unsafe { cls.as_ref() };

            if let Some(hash_fn) = unsafe { lookup_class_hash(cls_ref) } {
                let mark = w.root_mark();
                let r_inst = w.push_root(val);
                let hasher = unsafe { new_default_hasher_via_class(w) };
                if w.has_exception() {
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                if hasher.is_null() {
                    w.pop_roots_to(mark);
                    return Err(
                        "TypeError: DefaultHasher unavailable for custom Equals.hash hook"
                            .to_string(),
                    );
                }
                let r_hasher = w.push_root(hasher);
                let (vh, vp) = value_to_parts(w.get_root(r_inst));
                let (sh, sp) = value_to_parts(w.get_root(r_hasher));
                let mut out = Value::NULL;
                let w_ptr = ptr::from_mut(w).cast::<c_void>();
                unsafe { hash_fn(w_ptr, vh, vp, sh, sp, &raw mut out) };
                if w.has_exception() {
                    w.pop_roots_to(mark);
                    return Ok(1);
                }
                let finish_val =
                    unsafe { finish_default_hasher_via_class(w, w.get_root(r_hasher)) };
                w.pop_roots_to(mark);
                if w.has_exception() {
                    return Ok(1);
                }
                let h = finish_val.as_int().unwrap_or(0).cast_unsigned();
                return Ok(fold_hash_u32(splitmix64(h)));
            }

            let tag_raw = cls_ref.type_tag().raw();
            let cls_seed = if tag_raw != 0 {
                tag_raw
            } else {
                u64::from(fnv1a_32(cls_ref.name().as_bytes()))
            };
            let id = lazy_identity_id(ri_ref.identity_id());
            Ok(fold_hash_u32(splitmix64(
                0x3c6e_f372_fe94_f82b ^ cls_seed ^ id.rotate_left(17),
            )))
        }
        ObjectLayout::Future => {
            let fut = value_as_raw_ptr(val).cast::<FutureObject>();
            let id = u64::from(lazy_identity_id_u32(unsafe { &(*fut).identity_id }));
            Ok(fold_hash_u32(splitmix64(0xbb67_ae85_84ca_a73b ^ id)))
        }
        ObjectLayout::Type => {
            let ty_obj = unsafe { &*value_as_raw_ptr(val).cast::<TypeObject>() };
            let h = hash_canonical_ty(w, &ty_obj.ty);
            Ok(fold_hash_u32(splitmix64(0xa54f_f53a_5f1d_36f1 ^ h)))
        }
        ObjectLayout::RawFunction => {
            let addr = value_as_raw_ptr(val) as usize as u64;
            Ok(fold_hash_u32(splitmix64(0x510e_527f_ade6_82d1 ^ addr)))
        }
        ObjectLayout::RealizedFunction => {
            let raw = value_as_raw_ptr(val);
            let rf = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let rf_ref = unsafe { rf.as_ref() };
            let fn_addr = rf_ref.function().addr().as_ptr() as usize as u64;
            let tas = rf_ref.type_args();
            let mut acc = splitmix64(0x9b05_688c_2b3e_6c1f ^ fn_addr ^ (tas.len() as u64));
            for ta in tas {
                let ta_ty = unsafe { &ta.as_ref().ty };
                let th = hash_canonical_ty(w, ta_ty);
                acc = splitmix64(acc.rotate_left(13) ^ th);
            }
            Ok(fold_hash_u32(acc))
        }
        ObjectLayout::BoundMethod => {
            let raw = value_as_raw_ptr(val);
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let bm_ref = unsafe { bm.as_ref() };
            let fn_addr = bm_ref.function().addr().as_ptr() as usize as u64;
            let tas = bm_ref.type_args();
            let mut acc = splitmix64(0x1f83_d9ab_fb41_bd6b ^ fn_addr ^ (tas.len() as u64));
            for ta in tas {
                let ta_ty = unsafe { &ta.as_ref().ty };
                let th = hash_canonical_ty(w, ta_ty);
                acc = splitmix64(acc.rotate_left(13) ^ th);
            }
            if let Some(rh) = immediate_value_hash_u64(*bm_ref.receiver()) {
                acc = splitmix64(acc.rotate_left(17) ^ rh);
            }
            Ok(fold_hash_u32(acc))
        }
        ObjectLayout::Closure => {
            let raw = value_as_raw_ptr(val);
            let clo =
                unsafe { ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let id = lazy_identity_id(unsafe { clo.as_ref().identity_id() });
            Ok(fold_hash_u32(splitmix64(0x5be0_cd19_137e_2179 ^ id)))
        }
        ObjectLayout::HostClosure => {
            let raw = value_as_raw_ptr(val);
            let hc = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let handle_addr =
                ptr::from_ref::<()>(unsafe { &**hc.as_ref().handle() }) as usize as u64;
            Ok(fold_hash_u32(splitmix64(
                0x6a09_e667_f3bc_c908 ^ handle_addr,
            )))
        }
        other => Err(format!(
            "TypeError: value with layout {other:?} is not hashable"
        )),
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
        return w.alloc_string_val(combined);
    }
    let mut combined = String::with_capacity(total);
    combined.push_str(sa);
    combined.push_str(sb);
    w.alloc_string_val(&combined)
}

/// Reads a `SMOL_STRING`, `STRING`, or `STRING_SLICE` value as `(&str, char_count)`,
/// using the stored `char_len` for heap strings/slices and an ASCII fast path for `SmolString`.
#[inline]
unsafe fn read_str_and_char_len<'a>(val: Value) -> Option<(&'a str, usize)> {
    let layout = unsafe { value_layout(val) }?;
    let ptr = value_as_raw_ptr(val);
    match layout {
        ObjectLayout::SmolString => {
            let s = unsafe { smol_string_as_str(&*ptr.cast::<SmolStringObject>()) };
            let char_len = if s.is_ascii() {
                s.len()
            } else {
                s.chars().count()
            };
            Some((s, char_len))
        }
        ObjectLayout::String => {
            let obj = unsafe { &*ptr.cast::<StringObject>() };
            let s = string_object_as_str(obj);
            #[allow(clippy::cast_possible_truncation)]
            Some((s, obj.char_len as usize))
        }
        ObjectLayout::StringSlice => {
            let obj = unsafe { &*ptr.cast::<StringSliceObject>() };
            let s = string_slice_as_str(obj);
            Some((s, obj.char_len as usize))
        }
        _ => None,
    }
}

/// Returns the UTF-8 character count of a BAML string.
pub unsafe fn string_len(val: Value) -> i64 {
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return 0;
    };
    let ptr = value_as_raw_ptr(val);
    #[allow(clippy::cast_possible_wrap)]
    match layout {
        ObjectLayout::SmolString => {
            let s = unsafe { smol_string_as_str(&*ptr.cast::<SmolStringObject>()) };
            if s.is_ascii() {
                s.len() as i64
            } else {
                s.chars().count() as i64
            }
        }
        ObjectLayout::String => {
            let s = unsafe { &*ptr.cast::<StringObject>() };
            s.char_len as i64
        }
        ObjectLayout::StringSlice => {
            let s = unsafe { &*ptr.cast::<StringSliceObject>() };
            i64::from(s.char_len)
        }
        _ => 0,
    }
}

/// Returns the UTF-8 byte length of a BAML string.
pub unsafe fn string_byte_len(val: Value) -> i64 {
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return 0;
    };
    let ptr = value_as_raw_ptr(val);
    #[allow(clippy::cast_possible_wrap)]
    match layout {
        ObjectLayout::SmolString => {
            let s = unsafe { &*ptr.cast::<SmolStringObject>() };
            i64::from(s.len)
        }
        ObjectLayout::String => {
            let s = unsafe { &*ptr.cast::<StringObject>() };
            s.byte_len as i64
        }
        ObjectLayout::StringSlice => {
            let s = unsafe { &*ptr.cast::<StringSliceObject>() };
            i64::from(s.byte_len)
        }
        _ => 0,
    }
}

/// Slices a BAML string by UTF-8 character indices `[start, end)`.
///
/// Allocates a `SmolStringObject` for slices `<= 29` bytes, or a `StringSliceObject`
/// sharing the parent's `SharedStr` otherwise. Pure ASCII strings slice in O(1)
/// using the stored `char_len == byte_len` invariant.
pub unsafe fn string_slice(w: &mut OSWorker, val: Value, start: i64, end: i64) -> Value {
    let Some((s, char_count)) = (unsafe { read_str_and_char_len(val) }) else {
        return w.alloc_string_val("");
    };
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

    let (byte_start, byte_end) = if char_count == s.len() {
        // Pure ASCII: 1 char == 1 byte, O(1) with zero UTF-8 scans.
        (c_start, c_end)
    } else if char_len == 0 {
        (0, 0)
    } else {
        let byte_start = s
            .char_indices()
            .nth(c_start)
            .map_or(s.len(), |(idx, _)| idx);
        let rel_end = s[byte_start..]
            .char_indices()
            .nth(char_len)
            .map_or(s.len() - byte_start, |(idx, _)| idx);
        (byte_start, byte_start + rel_end)
    };
    let byte_len = byte_end - byte_start;

    if byte_len <= SmolStringObject::MAX_LEN {
        let mut buf = [0u8; SmolStringObject::MAX_LEN];
        buf[..byte_len].copy_from_slice(&s.as_bytes()[byte_start..byte_end]);
        let sub = std::str::from_utf8(&buf[..byte_len]).unwrap_or("");
        return w.alloc_string_val(sub);
    }

    match unsafe { value_layout(val) } {
        Some(ObjectLayout::String) => {
            let p = value_as_raw_ptr(val).cast::<StringObject>();
            if let Some(shared) = unsafe { (*p).text.clone() }
                && let (Ok(off_u32), Ok(len_u32), Ok(char_u32)) = (
                    u32::try_from(byte_start),
                    u32::try_from(byte_len),
                    u32::try_from(char_len),
                )
            {
                return w.alloc_string_slice_val(shared, off_u32, len_u32, char_u32);
            }
            let owned = s[byte_start..byte_end].to_owned();
            w.alloc_string_val(&owned)
        }
        Some(ObjectLayout::StringSlice) => {
            let p = value_as_raw_ptr(val).cast::<StringSliceObject>();
            let base_off = unsafe { (*p).offset as usize };
            let abs_start = base_off.saturating_add(byte_start);
            if let Some(shared) = unsafe { (*p).text.clone() }
                && let (Ok(off_u32), Ok(len_u32), Ok(char_u32)) = (
                    u32::try_from(abs_start),
                    u32::try_from(byte_len),
                    u32::try_from(char_len),
                )
            {
                return w.alloc_string_slice_val(shared, off_u32, len_u32, char_u32);
            }
            let owned = s[byte_start..byte_end].to_owned();
            w.alloc_string_val(&owned)
        }
        _ => {
            let owned = s[byte_start..byte_end].to_owned();
            w.alloc_string_val(&owned)
        }
    }
}

/// Splits a BAML string into an array of single-character `SmolStringObject`s in O(N).
pub unsafe fn string_chars(w: &mut OSWorker, val: Value) -> Value {
    let Some((_, char_count)) = (unsafe { read_str_and_char_len(val) }) else {
        return w.alloc_array_val(0, None);
    };
    if char_count == 0 {
        return w.alloc_array_val(0, None);
    }

    let mark = w.root_mark();
    let r_str = w.push_root(val);
    let arr_val = w.alloc_array_val(char_count, None);
    let r_arr = w.push_root(arr_val);

    let mut byte_off = 0usize;
    let mut i = 0usize;
    while i < char_count {
        let cur_str = w.get_root(r_str);
        let Some(s) = (unsafe { read_str(cur_str) }) else {
            break;
        };
        let mut buf = [0u8; 4];
        let ch_len = if let Some(&b) = s.as_bytes().get(byte_off) {
            if b < 0x80 {
                buf[0] = b;
                1
            } else if let Some(ch) = s[byte_off..].chars().next() {
                ch.encode_utf8(&mut buf).len()
            } else {
                break;
            }
        } else {
            break;
        };
        byte_off += ch_len;
        // SAFETY: `buf[..ch_len]` is either a 1-byte ASCII scalar or produced by `char::encode_utf8`.
        let ch_str = unsafe { std::str::from_utf8_unchecked(&buf[..ch_len]) };
        let ch_val = w.alloc_string_val(ch_str);

        let cur_arr = w.get_root(r_arr);
        let arr_obj = value_as_raw_ptr(cur_arr).cast::<ArrayObject>();
        let st_ptr = unsafe { (*arr_obj).ptr };
        let dst = unsafe { array_storage_data_ptr(st_ptr.addr().as_ptr().cast::<u8>()) };
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*dst.add(i) }, ch_val);
        // Publish `len = i + 1` before the next allocation safepoint so GC scans
        // all populated prefix elements (`arr_obj` is freshly allocated and unshared).
        unsafe {
            (*arr_obj).len = (i + 1) as u64;
        }
        i += 1;
    }

    let out = w.get_root(r_arr);
    w.pop_roots_to(mark);
    out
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
    if val.is_null() {
        return Some("null".to_string());
    }
    if val.is_omitted() {
        return Some("<omitted>".to_string());
    }
    if let Some(b) = val.as_boolean() {
        return Some(if b { "true" } else { "false" }.to_string());
    }
    if let Some(i) = val.as_int() {
        return Some(i.to_string());
    }
    if let Some(f) = val.as_float() {
        return Some(format_float(f));
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return Some(format!("<immediate tag={:?}>", val.header().type_tag()));
    };
    match layout {
        ObjectLayout::BigInt => Some(unsafe { bigint_to_num(val) }.to_string()),
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => {
            Some(unsafe { read_str(val).unwrap_or("") }.to_string())
        }
        ObjectLayout::EnumVariant => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            Some(unsafe { &*(*ev).name }.to_string())
        }
        ObjectLayout::Type => {
            let ty_obj = unsafe { &*value_as_raw_ptr(val).cast::<TypeObject>() };
            Some(ty_obj.ty.to_string())
        }
        ObjectLayout::RustInstance => {
            let raw = value_as_raw_ptr(val);
            let inst = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let inst_ref = unsafe { inst.as_ref() };
            let cls_ref = unsafe { inst_ref.class().as_ref() };
            Some(format!("{} {{ <rust> }}", &**cls_ref.name()))
        }
        ObjectLayout::Instance => {
            let mark = worker.root_mark();
            let r_inst = worker.push_root(val);
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let class_ptr = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { class_ptr.as_ref() };

            if !skip_top_hook && let Some(to_str_fn) = unsafe { lookup_class_to_string(cls_ref) } {
                let mut out = Value::NULL;
                let (ih, ip) = value_to_parts(worker.get_root(r_inst));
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
                let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
                let field_val =
                    unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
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
        ObjectLayout::Array => {
            let mark = worker.root_mark();
            let r_arr = worker.push_root(val);
            let mut buf = String::from("[");
            let mut i = 0usize;
            loop {
                let cur_arr = value_as_raw_ptr(worker.get_root(r_arr)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                if i >= cur_len {
                    break;
                }
                if i > 0 {
                    buf.push_str(", ");
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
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
        ObjectLayout::Map => {
            let mark = worker.root_mark();
            let r_map = worker.push_root(val);
            let mut buf = String::from("{");
            let mut first = true;
            let cur_map = value_as_raw_ptr(worker.get_root(r_map)).cast::<MapObject>();
            let (entries_ptr, _) = unsafe { snapshot_map_backing(cur_map) };
            let used = unsafe {
                (&*(&raw const (*cur_map).used).cast::<AtomicU32>()).load(Ordering::Acquire)
            } as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            if cap > 0 && used > 0 {
                let limit = used.min(cap);
                let r_entries = worker.push_root(unsafe {
                    Value::object(TAG_OBJ_GENERIC, entries_ptr.cast::<Object>())
                });
                for i in 0..limit {
                    let cur_entries_raw = value_as_raw_ptr(worker.get_root(r_entries));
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
                    let hashes = unsafe { map_entries_hashes_ptr_raw(cur_entries_raw, cur_cap) };
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec = unsafe { &*map_entries_records_ptr(cur_entries_raw).add(i) };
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
        ObjectLayout::Tuple => {
            let mark = worker.root_mark();
            let r_tup = worker.push_root(val);
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let mut buf = String::from("(");
            for i in 0..len {
                if i > 0 {
                    buf.push_str(", ");
                }
                let cur_raw = value_as_raw_ptr(worker.get_root(r_tup));
                let slots = unsafe { tuple_data_ptr(cur_raw) };
                let elem = unsafe { (*slots.add(i)).value };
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
        ObjectLayout::Bytes => {
            let b = value_as_raw_ptr(val).cast::<BytesObject>();
            Some(format!("<uint8array len={}>", unsafe { (*b).len }))
        }
        ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::HostClosure => Some("<function>".to_string()),
        ObjectLayout::Future => Some("<future>".to_string()),
        other => Some(format!("<object layout={other:?}>")),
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
    match unsafe { value_layout(arr) } {
        Some(ObjectLayout::Array) => {
            let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
            let len =
                unsafe { (&*(&raw const (*obj).len).cast::<AtomicU64>()).load(Ordering::Acquire) };
            #[allow(clippy::cast_possible_wrap)]
            {
                len as i64
            }
        }
        Some(ObjectLayout::Bytes) => {
            let obj = value_as_raw_ptr(arr).cast::<BytesObject>();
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
    let layout = unsafe { value_layout(arr) };
    if layout == Some(ObjectLayout::Bytes) {
        let obj = unsafe { &*value_as_raw_ptr(arr).cast::<BytesObject>() };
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
    if layout != Some(ObjectLayout::Array) {
        throw_panic_message(w, "IndexOutOfBounds: expected array");
        return Value::NULL;
    }
    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    let (len, st) = unsafe { snapshot_array_len_and_storage(obj) };
    let Some(idx) = resolve_array_index(len, index) else {
        throw_panic_message(
            w,
            &format!("IndexOutOfBounds: index {index} out of range for length {len}"),
        );
        return Value::NULL;
    };
    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
    unsafe { (*data.add(idx)).get_relaxed() }
}

/// Lock-serialized bounds-checked array (or `uint8array`) write (never allocates/throws
/// while holding `LOCKED`). For `uint8array`, masks `val` to the low 8 bits (`& 0xff`).
pub unsafe fn array_set(w: &mut OSWorker, arr: Value, index: i64, val: Value) {
    let layout = unsafe { value_layout(arr) };
    if layout == Some(ObjectLayout::Bytes) {
        let Some(ival) = val.as_int() else {
            w.throw_message("TypeError: uint8array index assignment requires int");
            return;
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte = (ival & 0xff) as u8;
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
    if layout != Some(ObjectLayout::Array) {
        throw_panic_message(w, "IndexOutOfBounds: expected array");
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_val = w.push_root(val);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let st = unsafe { (*obj).ptr };
    let resolved = resolve_array_index(len, index);
    if let Some(idx) = resolved {
        let cur_val = w.get_root(r_val);
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
        unsafe {
            w.heap().store_slot(w.no_gc(), &*data.add(idx), cur_val);
            unlock_container(obj);
        }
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
}

/// Lock-serialized append to `arr` with optimistic pre-allocation on growth:
/// NEVER allocates or triggers GC while holding `LOCKED`, and publishes
/// `(new_len, ptr)` atomically via ONE 128-bit `atomic_store_u128_pub`.
pub unsafe fn array_push(w: &mut OSWorker, arr: Value, val: Value) {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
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
        let st = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *st.as_ref().capacity() } as usize;

        // Fast path: fits in existing storage.
        if len < cap {
            let v = w.get_root(r_val);
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                w.heap().store_slot(w.no_gc(), &*data.add(len), v);
                publish_array_len_and_storage(w, obj, len + 1, st);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        // Growth needed: release LOCKED BEFORE allocating new ArrayStorageObject!
        let desired_cap = if cap == 0 { 4 } else { cap.saturating_mul(2) };
        unsafe { unlock_container(obj) };

        let new_storage = w.alloc_array_storage(desired_cap);
        let r_new_storage =
            w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_storage.cast::<Object>()) });

        // Re-acquire LOCKED on possibly GC-relocated ArrayObject.
        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let cur_len = unsafe { (*obj).len as usize };
        let cur_st = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cur_cap = unsafe { *cur_st.as_ref().capacity() } as usize;

        if cur_len < cur_cap {
            // Another writer already grew the array; push into existing storage directly.
            let v = w.get_root(r_val);
            let data = unsafe { array_storage_data_ptr(cur_st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                w.heap().store_slot(w.no_gc(), &*data.add(cur_len), v);
                publish_array_len_and_storage(w, obj, cur_len + 1, cur_st);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        if cur_len < desired_cap {
            // Install our pre-allocated storage, copy elements, and publish atomically.
            let prealloc_raw = value_as_raw_ptr(w.get_root(r_new_storage));
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            let v = w.get_root(r_val);
            let no_gc = w.no_gc();
            unsafe {
                let dst = array_storage_data_ptr(prealloc_raw);
                if cur_len > 0 {
                    let src = array_storage_data_ptr(cur_st.addr().as_ptr().cast::<u8>());
                    for i in 0..cur_len {
                        w.heap()
                            .store_slot(no_gc, &*dst.add(i), (*src.add(i)).get_relaxed());
                    }
                }
                w.heap().store_slot(no_gc, &*dst.add(cur_len), v);
                publish_array_len_and_storage(w, obj, cur_len + 1, prealloc);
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
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        w.throw_message("TypeError: expected array for pop");
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let st = unsafe { (*obj).ptr };
    if len == 0 {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    }

    let val = unsafe {
        let new_len = len - 1;
        let data = array_storage_data_ptr(st.addr().as_ptr().cast::<u8>());
        let popped = (*data.add(new_len)).get_relaxed();
        // Shrink visible length atomically without overwriting `data[new_len]`:
        // concurrent wait-free `array_get` readers holding an older `(len, ptr)`
        // snapshot continue reading valid values, while Stop-The-World GC
        // clears dead tail slots `storage.data[arr.len..storage.capacity]` to `Value::NULL`.
        publish_array_len_and_storage(w, obj, new_len, st);
        unlock_container(obj);
        popped
    };
    w.pop_roots_to(mark);
    val
}

/// Lock-serialized clear of `arr` (`len = 0`), leaving dead tail slots to be
/// cleared by Stop-The-World GC so concurrent wait-free readers remain safe.
pub unsafe fn array_clear(w: &mut OSWorker, arr: Value) {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    let storage = unsafe { (*obj).ptr };
    unsafe {
        publish_array_len_and_storage(w, obj, 0, storage);
        unlock_container(obj);
    }
    w.pop_roots_to(mark);
}

/// Returns a new array containing elements `[start, end)` of `arr`.
pub unsafe fn array_slice(w: &mut OSWorker, arr: Value, start: i64, end: i64) -> Value {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return w.alloc_array_val(0, None);
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
    let elem_ty = Some(unsafe { (*obj).ty });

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

    let out = w.alloc_array_val(slice_len, elem_ty);
    if slice_len > 0 {
        let src_arr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
        let dst_arr = value_as_raw_ptr(out).cast::<ArrayObject>();
        let (cur_len, src_st) = unsafe { snapshot_array_len_and_storage(src_arr) };
        let actual_len = cur_len.saturating_sub(s).min(slice_len);
        let dst_st = unsafe { (*dst_arr).ptr };
        if actual_len > 0 {
            let no_gc = w.no_gc();
            unsafe {
                let src = array_storage_data_ptr(src_st.addr().as_ptr().cast::<u8>()).add(s);
                let dst = array_storage_data_ptr(dst_st.addr().as_ptr().cast::<u8>());
                for i in 0..actual_len {
                    w.heap()
                        .store_slot(no_gc, &*dst.add(i), (*src.add(i)).get_relaxed());
                }
                publish_array_len_and_storage(w, dst_arr, actual_len, dst_st);
            }
        }
    }

    w.pop_roots_to(mark);
    out
}

/// Joins an array's elements into a string separated by `sep`.
pub unsafe fn array_join(w: &mut OSWorker, arr: Value, sep: Value) -> Value {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return w.alloc_string_val("");
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_sep = w.push_root(sep);

    let sep_str = unsafe { read_str(w.get_root(r_sep)).unwrap_or("") }.to_string();
    let mut out = String::new();
    let mut i = 0usize;
    loop {
        let cur_arr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
        let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
        if i >= cur_len {
            break;
        }
        if i > 0 {
            out.push_str(&sep_str);
        }
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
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
    w.alloc_string_val(&out)
}

/// Returns a new array containing the elements of `arr` in reverse order.
pub unsafe fn array_reverse(w: &mut OSWorker, arr: Value) -> Value {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return w.alloc_array_val(0, None);
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
    let elem_ty = Some(unsafe { (*obj).ty });

    let out = w.alloc_array_val(len, elem_ty);
    if len > 0 {
        let src_arr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
        let dst_arr = value_as_raw_ptr(out).cast::<ArrayObject>();
        let (cur_len, src_st) = unsafe { snapshot_array_len_and_storage(src_arr) };
        let copy_len = cur_len.min(len);
        let dst_st = unsafe { (*dst_arr).ptr };
        if copy_len > 0 {
            let no_gc = w.no_gc();
            unsafe {
                let src = array_storage_data_ptr(src_st.addr().as_ptr().cast::<u8>());
                let dst = array_storage_data_ptr(dst_st.addr().as_ptr().cast::<u8>());
                for i in 0..copy_len {
                    w.heap().store_slot(
                        no_gc,
                        &*dst.add(i),
                        (*src.add(copy_len - 1 - i)).get_relaxed(),
                    );
                }
                publish_array_len_and_storage(w, dst_arr, copy_len, dst_st);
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

    let (len_a, elem_ty) = if unsafe { value_layout(a) } == Some(ObjectLayout::Array) {
        let obj = value_as_raw_ptr(a).cast::<ArrayObject>();
        let (l, _) = unsafe { snapshot_array_len_and_storage(obj) };
        (l, Some(unsafe { (*obj).ty }))
    } else {
        (0, None)
    };
    let len_b = if unsafe { value_layout(b) } == Some(ObjectLayout::Array) {
        let obj = value_as_raw_ptr(b).cast::<ArrayObject>();
        unsafe { snapshot_array_len_and_storage(obj).0 }
    } else {
        0
    };
    let total = len_a.checked_add(len_b).expect("array length overflow");

    let out = w.alloc_array_val(total, elem_ty);
    if total > 0 {
        let dst_arr = value_as_raw_ptr(out).cast::<ArrayObject>();
        let dst_st = unsafe { (*dst_arr).ptr };
        let no_gc = w.no_gc();
        unsafe {
            let dst = array_storage_data_ptr(dst_st.addr().as_ptr().cast::<u8>());
            let mut written = 0usize;
            if len_a > 0 {
                let src_a = value_as_raw_ptr(w.get_root(ra)).cast::<ArrayObject>();
                let (cur_a, st_a) = snapshot_array_len_and_storage(src_a);
                let n_a = cur_a.min(len_a);
                if n_a > 0 {
                    let src = array_storage_data_ptr(st_a.addr().as_ptr().cast::<u8>());
                    for i in 0..n_a {
                        w.heap()
                            .store_slot(no_gc, &*dst.add(written), (*src.add(i)).get_relaxed());
                        written += 1;
                    }
                }
            }
            if len_b > 0 {
                let src_b = value_as_raw_ptr(w.get_root(rb)).cast::<ArrayObject>();
                let (cur_b, st_b) = snapshot_array_len_and_storage(src_b);
                let n_b = cur_b.min(len_b);
                if n_b > 0 {
                    let src = array_storage_data_ptr(st_b.addr().as_ptr().cast::<u8>());
                    for i in 0..n_b {
                        w.heap()
                            .store_slot(no_gc, &*dst.add(written), (*src.add(i)).get_relaxed());
                        written += 1;
                    }
                }
            }
            publish_array_len_and_storage(w, dst_arr, written, dst_st);
        }
    }

    w.pop_roots_to(mark);
    out
}

// ============================================================================
// Map operations (Epoch Seqlock Reads + Lock-Serialized Writes)
// ============================================================================

/// Fast structural key equality for map lookups (non-allocating).
unsafe fn map_key_eq(w: &OSWorker, a: Value, b: Value) -> bool {
    unsafe { map_key_eq_depth(w, a, b, 0) }
}

unsafe fn map_key_eq_depth(w: &OSWorker, a: Value, b: Value, depth: usize) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        return false;
    }
    if unsafe { value_layout(a) } == Some(ObjectLayout::Cell) {
        let cell = value_as_raw_ptr(a).cast::<CellObject>();
        let inner = unsafe { (*cell).value.get_relaxed() };
        return unsafe { map_key_eq_depth(w, inner, b, depth + 1) };
    }
    if unsafe { value_layout(b) } == Some(ObjectLayout::Cell) {
        let cell = value_as_raw_ptr(b).cast::<CellObject>();
        let inner = unsafe { (*cell).value.get_relaxed() };
        return unsafe { map_key_eq_depth(w, a, inner, depth + 1) };
    }
    if a.is_null() && b.is_null() {
        return true;
    }
    if a.is_omitted() && b.is_omitted() {
        return true;
    }
    if let (Some(ba), Some(bb)) = (a.as_boolean(), b.as_boolean()) {
        return ba == bb;
    }
    if let (Some(ia), Some(ib)) = (a.as_int(), b.as_int()) {
        return ia == ib;
    }
    if let (Some(fa), Some(fb)) = (a.as_float(), b.as_float()) {
        return (fa.is_nan() && fb.is_nan()) || fa == fb;
    }
    let (Some(la), Some(lb)) = (unsafe { value_layout(a) }, unsafe { value_layout(b) }) else {
        return false;
    };
    if matches!(
        la,
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice
    ) && matches!(
        lb,
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice
    ) {
        return unsafe { string_eq(a, b) };
    }
    if la != lb {
        return false;
    }
    match la {
        ObjectLayout::BigInt => unsafe { bigint_eq(a, b) },
        ObjectLayout::EnumVariant => {
            let ea = value_as_raw_ptr(a).cast::<EnumVariantObject>();
            let eb = value_as_raw_ptr(b).cast::<EnumVariantObject>();
            unsafe { (*ea).owner == (*eb).owner && (*ea).index == (*eb).index }
        }
        ObjectLayout::Type => {
            if value_raw_payload(a) == value_raw_payload(b) {
                return true;
            }
            let ta = unsafe { &*value_as_raw_ptr(a).cast::<TypeObject>() };
            let tb = unsafe { &*value_as_raw_ptr(b).cast::<TypeObject>() };
            let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
            baml_type::normalize::TypeContext::equivalent(&ctx, ta.ty.as_ty(), tb.ty.as_ty())
        }
        ObjectLayout::Bytes => match (unsafe { read_bytes_slice(a) }, unsafe {
            read_bytes_slice(b)
        }) {
            (Some(sa), Some(sb)) => sa == sb,
            _ => false,
        },
        ObjectLayout::Tuple => {
            let pa = value_as_raw_ptr(a);
            let pb = value_as_raw_ptr(b);
            let ta_obj =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(pa.cast())) };
            let tb_obj =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(pb.cast())) };
            let len = unsafe { *ta_obj.as_ref().len() } as usize;
            if len != unsafe { *tb_obj.as_ref().len() } as usize {
                return false;
            }
            let sa = unsafe { tuple_data_ptr(pa) };
            let sb = unsafe { tuple_data_ptr(pb) };
            for i in 0..len {
                let va = unsafe { (*sa.add(i)).value };
                let vb = unsafe { (*sb.add(i)).value };
                if !unsafe { map_key_eq_depth(w, va, vb, depth + 1) } {
                    return false;
                }
            }
            true
        }
        ObjectLayout::Instance => {
            if value_raw_payload(a) == value_raw_payload(b) {
                return true;
            }
            let pa = value_as_raw_ptr(a);
            let pb = value_as_raw_ptr(b);
            let ia =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(pa.cast())) };
            let ib =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(pb.cast())) };
            let ca = unsafe { *ia.as_ref().class() };
            let cb = unsafe { *ib.as_ref().class() };
            if ca != cb {
                return false;
            }
            let ca_ref = unsafe { ca.as_ref() };
            let type_args = usize::from(*ca_ref.type_args());
            let field_count = usize::from(*ca_ref.field_count());
            let sa = unsafe { instance_slots_ptr(pa) };
            let sb = unsafe { instance_slots_ptr(pb) };
            for i in 0..field_count {
                let va = unsafe { (*sa.add(type_args + i)).get_relaxed() };
                let vb = unsafe { (*sb.add(type_args + i)).get_relaxed() };
                if !unsafe { map_key_eq_depth(w, va, vb, depth + 1) } {
                    return false;
                }
            }
            true
        }
        ObjectLayout::Array => {
            if value_raw_payload(a) == value_raw_payload(b) {
                return true;
            }
            let aa = value_as_raw_ptr(a).cast::<ArrayObject>();
            let ab = value_as_raw_ptr(b).cast::<ArrayObject>();
            let (la, sta) = unsafe { snapshot_array_len_and_storage(aa) };
            let (lb, stb) = unsafe { snapshot_array_len_and_storage(ab) };
            if la != lb {
                return false;
            }
            let da = unsafe { array_storage_data_ptr(sta.addr().as_ptr().cast::<u8>()) };
            let db = unsafe { array_storage_data_ptr(stb.addr().as_ptr().cast::<u8>()) };
            for i in 0..la {
                let va = unsafe { (*da.add(i)).get_relaxed() };
                let vb = unsafe { (*db.add(i)).get_relaxed() };
                if !unsafe { map_key_eq_depth(w, va, vb, depth + 1) } {
                    return false;
                }
            }
            true
        }
        ObjectLayout::Map => {
            if value_raw_payload(a) == value_raw_payload(b) {
                return true;
            }
            let ma = value_as_raw_ptr(a).cast::<MapObject>();
            let mb = value_as_raw_ptr(b).cast::<MapObject>();
            let len_a =
                unsafe { (&*(&raw const (*ma).len).cast::<AtomicU32>()).load(Ordering::Acquire) };
            let len_b =
                unsafe { (&*(&raw const (*mb).len).cast::<AtomicU32>()).load(Ordering::Acquire) };
            if len_a != len_b {
                return false;
            }
            if len_a == 0 {
                return true;
            }
            let (entries_a, _) = unsafe { snapshot_map_backing(ma) };
            let used_a =
                unsafe { (&*(&raw const (*ma).used).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap_a = unsafe { *entries_a.as_ref().capacity() } as usize;
            let (entries_b, index_b) = unsafe { snapshot_map_backing(mb) };
            let used_b =
                unsafe { (&*(&raw const (*mb).used).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap_b = unsafe { *entries_b.as_ref().capacity() } as usize;
            if cap_a == 0 || cap_b == 0 {
                return false;
            }
            let raw_a = entries_a.addr().as_ptr().cast::<u8>();
            let rec_a = unsafe { map_entries_records_ptr(raw_a) };
            let hashes_a = unsafe { map_entries_hashes_ptr_raw(raw_a, cap_a) };
            let raw_b = entries_b.addr().as_ptr().cast::<u8>();
            let rec_b = unsafe { map_entries_records_ptr(raw_b) };
            let hashes_b = unsafe { map_entries_hashes_ptr_raw(raw_b, cap_b) };
            let limit_a = used_a.min(cap_a);
            let limit_b = used_b.min(cap_b);

            for i in 0..limit_a {
                let ha = unsafe { (&*hashes_a.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                if ha == 0 {
                    continue;
                }
                let ra = unsafe { &*rec_a.add(i) };
                let ka = ra.key.get_relaxed();
                let va = ra.value.get_relaxed();

                let mut matched = false;
                if let Some(idx_b) = index_b {
                    let idx_raw = idx_b.addr().as_ptr().cast::<u8>();
                    #[allow(clippy::cast_possible_truncation)]
                    let slot_count = unsafe { *idx_b.as_ref().slot_count() } as usize;
                    if slot_count < 2 || !slot_count.is_power_of_two() {
                        return false;
                    }
                    let mask = slot_count - 1;
                    let slots = unsafe { map_index_slots_ptr(idx_raw) };
                    let mut bucket = (ha as usize) & mask;
                    for _ in 0..slot_count {
                        let slot = unsafe {
                            (&*slots.add(bucket).cast::<AtomicU64>()).load(Ordering::Acquire)
                        };
                        if slot == MAP_SLOT_EMPTY {
                            break;
                        }
                        if slot != MAP_SLOT_TOMBSTONE {
                            let (sh, ei) = unpack_map_slot(slot);
                            if sh == ha && ei < cap_b {
                                let hb = unsafe {
                                    (&*hashes_b.add(ei).cast::<AtomicU32>()).load(Ordering::Relaxed)
                                };
                                if hb == ha {
                                    let rb = unsafe { &*rec_b.add(ei) };
                                    if unsafe {
                                        map_key_eq_depth(w, rb.key.get_relaxed(), ka, depth + 1)
                                    } {
                                        matched = unsafe {
                                            map_key_eq_depth(
                                                w,
                                                rb.value.get_relaxed(),
                                                va,
                                                depth + 1,
                                            )
                                        };
                                        break;
                                    }
                                }
                            }
                        }
                        bucket = (bucket + 1) & mask;
                    }
                } else {
                    for j in 0..limit_b {
                        let hb = unsafe {
                            (&*hashes_b.add(j).cast::<AtomicU32>()).load(Ordering::Acquire)
                        };
                        if hb == ha {
                            let rb = unsafe { &*rec_b.add(j) };
                            if unsafe { map_key_eq_depth(w, rb.key.get_relaxed(), ka, depth + 1) } {
                                matched = unsafe {
                                    map_key_eq_depth(w, rb.value.get_relaxed(), va, depth + 1)
                                };
                                break;
                            }
                        }
                    }
                }
                if !matched {
                    return false;
                }
            }
            true
        }
        ObjectLayout::Future => {
            if value_raw_payload(a) == value_raw_payload(b) {
                return true;
            }
            let fa = value_as_raw_ptr(a).cast::<FutureObject>();
            let fb = value_as_raw_ptr(b).cast::<FutureObject>();
            let id_a = unsafe { (*fa).identity_id.load(Ordering::Relaxed) };
            let id_b = unsafe { (*fb).identity_id.load(Ordering::Relaxed) };
            id_a != 0 && id_a == id_b
        }
        ObjectLayout::RealizedFunction => {
            if value_raw_payload(a) == value_raw_payload(b) {
                return true;
            }
            let la = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(a).cast(),
                ))
            };
            let rb = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(b).cast(),
                ))
            };
            let (la_ref, rb_ref) = unsafe { (la.as_ref(), rb.as_ref()) };
            if la_ref.function() != rb_ref.function()
                || la_ref.type_args().len() != rb_ref.type_args().len()
            {
                return false;
            }
            let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
            la_ref
                .type_args()
                .iter()
                .zip(rb_ref.type_args().iter())
                .all(|(ta, tb)| {
                    let ta_ty = unsafe { &ta.as_ref().ty };
                    let tb_ty = unsafe { &tb.as_ref().ty };
                    baml_type::normalize::TypeContext::equivalent(
                        &ctx,
                        ta_ty.as_ty(),
                        tb_ty.as_ty(),
                    )
                })
        }
        ObjectLayout::BoundMethod => {
            if value_raw_payload(a) == value_raw_payload(b) {
                return true;
            }
            let la = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(a).cast(),
                ))
            };
            let rb = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(b).cast(),
                ))
            };
            let (la_ref, rb_ref) = unsafe { (la.as_ref(), rb.as_ref()) };
            if la_ref.function() != rb_ref.function()
                || la_ref.type_args().len() != rb_ref.type_args().len()
            {
                return false;
            }
            let recv_a = *la_ref.receiver();
            let recv_b = *rb_ref.receiver();
            let same_recv = if let (Some(fa), Some(fb)) = (recv_a.as_float(), recv_b.as_float()) {
                fa == fb || (fa.is_nan() && fb.is_nan())
            } else {
                value_to_parts(recv_a) == value_to_parts(recv_b)
            };
            if !same_recv {
                return false;
            }
            let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
            la_ref
                .type_args()
                .iter()
                .zip(rb_ref.type_args().iter())
                .all(|(ta, tb)| {
                    let ta_ty = unsafe { &ta.as_ref().ty };
                    let tb_ty = unsafe { &tb.as_ref().ty };
                    baml_type::normalize::TypeContext::equivalent(
                        &ctx,
                        ta_ty.as_ty(),
                        tb_ty.as_ty(),
                    )
                })
        }
        ObjectLayout::HostClosure => {
            let la = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(a).cast(),
                ))
            };
            let rb = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(b).cast(),
                ))
            };
            unsafe {
                ptr::eq(
                    &raw const **la.as_ref().handle(),
                    &raw const **rb.as_ref().handle(),
                )
            }
        }
        _ => value_raw_payload(a) == value_raw_payload(b),
    }
}

/// Returns `true` if `val` (or any nested instance/tuple/array/map/cell element) carries a
/// custom `baml.ops.Equals` hook that must be invoked outside seqlock/container locks.
unsafe fn map_key_needs_custom_eq(val: Value, depth: usize) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        return false;
    }
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Cell) => {
            let cell = value_as_raw_ptr(val).cast::<CellObject>();
            let inner = unsafe { (*cell).value.get_relaxed() };
            unsafe { map_key_needs_custom_eq(inner, depth + 1) }
        }
        Some(ObjectLayout::RustInstance) => {
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let cls_ref = unsafe { ri.as_ref().class().as_ref() };
            unsafe { lookup_class_eq(cls_ref).is_some() }
        }
        Some(ObjectLayout::Instance) => {
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls_ref = unsafe { inst.as_ref().class().as_ref() };
            if unsafe { lookup_class_eq(cls_ref).is_some() } {
                return true;
            }
            let type_args = usize::from(*cls_ref.type_args());
            let field_count = usize::from(*cls_ref.field_count());
            let slots = unsafe { instance_slots_ptr(raw) };
            for i in 0..field_count {
                let fv = unsafe { (*slots.add(type_args + i)).get_relaxed() };
                if unsafe { map_key_needs_custom_eq(fv, depth + 1) } {
                    return true;
                }
            }
            false
        }
        Some(ObjectLayout::Tuple) => {
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let slots = unsafe { tuple_data_ptr(raw) };
            for i in 0..len {
                let ev = unsafe { (*slots.add(i)).value };
                if unsafe { map_key_needs_custom_eq(ev, depth + 1) } {
                    return true;
                }
            }
            false
        }
        Some(ObjectLayout::Array) => {
            let arr = value_as_raw_ptr(val).cast::<ArrayObject>();
            let (len, st) = unsafe { snapshot_array_len_and_storage(arr) };
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            for i in 0..len {
                let ev = unsafe { (*data.add(i)).get_relaxed() };
                if unsafe { map_key_needs_custom_eq(ev, depth + 1) } {
                    return true;
                }
            }
            false
        }
        Some(ObjectLayout::Map) => {
            let m = value_as_raw_ptr(val).cast::<MapObject>();
            let (entries, _) = unsafe { snapshot_map_backing(m) };
            let used =
                unsafe { (&*(&raw const (*m).used).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries.as_ref().capacity() } as usize;
            if cap > 0 && used > 0 {
                let raw = entries.addr().as_ptr().cast::<u8>();
                let records = unsafe { map_entries_records_ptr(raw) };
                let hashes = unsafe { map_entries_hashes_ptr_raw(raw, cap) };
                let limit = used.min(cap);
                for i in 0..limit {
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec = unsafe { &*records.add(i) };
                    if unsafe { map_key_needs_custom_eq(rec.key.get_relaxed(), depth + 1) }
                        || unsafe { map_key_needs_custom_eq(rec.value.get_relaxed(), depth + 1) }
                    {
                        return true;
                    }
                }
            }
            false
        }
        _ => false,
    }
}

/// Probes a **locked** `MapObject` for `key` with precomputed non-zero `hash`.
///
/// - When `index` is `None` (small map `<= 8`), scans `hashes[0..used]` linearly and
///   returns `Ok((entry_index, None))` if found, or `Err(None)` if absent.
/// - When `index` is `Some`, probes `MapIndexObject::slots` and returns
///   `Ok((entry_index, Some(bucket_index)))` if found, or `Err(Some(first_insert_bucket))`.
unsafe fn map_probe_locked(
    w: &OSWorker,
    map: *mut MapObject,
    key: Value,
    hash: u32,
) -> Result<(usize, Option<usize>), Option<usize>> {
    let entries_ptr = unsafe { (*map).entries };
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
    let records = unsafe { map_entries_records_ptr(entries_raw) };
    let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };

    let Some(index_ptr) = (unsafe { (*map).index }) else {
        // Small map linear scan over `0..used`.
        let used = (unsafe { (*map).used } as usize).min(cap);
        for i in 0..used {
            let entry_hash =
                unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Relaxed) };
            if entry_hash == hash {
                let rec = unsafe { &*records.add(i) };
                if unsafe { map_key_eq(w, rec.key.get_relaxed(), key) } {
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
    let slots = unsafe { map_index_slots_ptr(index_raw) };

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
                    if unsafe { map_key_eq(w, rec.key.get_relaxed(), key) } {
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
    w: &OSWorker,
    map: *const MapObject,
    key: Value,
    hash: u32,
) -> MapProbeOutcome {
    let len = unsafe { (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) };
    let used = unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Relaxed) }
        as usize;
    // Atomically snapshot `(entries, index)` together via 128-bit load + Acquire fence.
    let (entries_ptr, index_opt) = unsafe { snapshot_map_backing(map) };

    if len == 0 {
        return MapProbeOutcome::NotFound;
    }

    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let entries_cap = unsafe {
        (&*entries_raw
            .add(bex2_abi::MAP_ENTRIES_CAPACITY_OFFSET)
            .cast::<AtomicU64>())
            .load(Ordering::Relaxed) as usize
    };
    if entries_cap == 0 {
        return MapProbeOutcome::Retry;
    }

    let records = unsafe { map_entries_records_ptr(entries_raw) };
    let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, entries_cap) };

    // Small-map linear scan (`index == None`).
    let Some(index_ptr) = index_opt else {
        let limit = used.min(entries_cap);
        for i in 0..limit {
            let entry_hash =
                unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
            if entry_hash == hash {
                let rec = unsafe { &*records.add(i) };
                let entry_key = rec.key.get_relaxed();
                if unsafe { map_key_eq(w, entry_key, key) } {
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
            .add(bex2_abi::MAP_INDEX_SLOT_COUNT_OFFSET)
            .cast::<AtomicU64>())
            .load(Ordering::Relaxed) as usize
    };
    if slot_count < 2 || !slot_count.is_power_of_two() {
        return MapProbeOutcome::Retry;
    }

    let mask = slot_count - 1;
    let slots = unsafe { map_index_slots_ptr(index_raw) };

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
                    if unsafe { map_key_eq(w, entry_key, key) } {
                        return MapProbeOutcome::Found(rec.value.get_relaxed());
                    }
                }
            }
        }
        bucket = (bucket + 1) & mask;
    }

    MapProbeOutcome::Retry
}

/// Probes a locked `MapObject` for `r_key`, invoking custom `baml.ops.Equals` hooks
/// safely outside `LOCKED` if `map_key_needs_custom_eq` is true.
///
/// - On `Ok((locked_obj, probe_res))`: the caller holds `LOCKED` on `locked_obj`
///   (re-fetched from `r_map` in case GC ran while unlocked) and `probe_res` has the
///   same meaning as [`map_probe_locked`].
/// - On `Err(())`: the lock is NOT held; either an exception was raised (check
///   `w.has_exception()`) or a concurrent writer modified the map so the caller
///   should retry its loop.
#[allow(clippy::type_complexity)]
unsafe fn map_probe_or_custom_eq_locked(
    w: &mut OSWorker,
    r_map: usize,
    r_key: usize,
    hash: u32,
    obj: *mut MapObject,
) -> Result<
    (
        *mut MapObject,
        Result<(usize, Option<usize>), Option<usize>>,
    ),
    (),
> {
    let cur_key = w.get_root(r_key);
    if !unsafe { map_key_needs_custom_eq(cur_key, 0) } {
        return Ok((obj, unsafe { map_probe_locked(w, obj, cur_key, hash) }));
    }

    let entries_ptr = unsafe { (*obj).entries };
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
    let records = unsafe { map_entries_records_ptr(entries_raw) };
    let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };

    let mut candidates: Vec<(usize, Option<usize>, Value)> = Vec::new();
    let first_insert_bucket = match unsafe { (*obj).index } {
        None => {
            let used = (unsafe { (*obj).used } as usize).min(cap);
            for i in 0..used {
                let entry_hash =
                    unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Relaxed) };
                if entry_hash == hash {
                    let rec = unsafe { &*records.add(i) };
                    candidates.push((i, None, rec.key.get_relaxed()));
                }
            }
            None
        }
        Some(index_ptr) => {
            let index_raw = index_ptr.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let slot_count = unsafe { *index_ptr.as_ref().slot_count() } as usize;
            debug_assert!(slot_count >= 2 && slot_count.is_power_of_two());
            let mask = slot_count - 1;
            let slots = unsafe { map_index_slots_ptr(index_raw) };
            let mut bucket = (hash as usize) & mask;
            let mut first_tombstone: Option<usize> = None;
            loop {
                let slot =
                    unsafe { (&*slots.add(bucket).cast::<AtomicU64>()).load(Ordering::Relaxed) };
                if slot == MAP_SLOT_EMPTY {
                    break Some(first_tombstone.unwrap_or(bucket));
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
                            candidates.push((entry_idx, Some(bucket), rec.key.get_relaxed()));
                        }
                    }
                }
                bucket = (bucket + 1) & mask;
            }
        }
    };

    if candidates.is_empty() {
        return Ok((obj, Err(first_insert_bucket)));
    }

    let saved_epoch = unsafe { (*obj).epoch.load(Ordering::Relaxed) };
    unsafe { unlock_container(obj) };

    let cmark = w.root_mark();
    let rooted: Vec<(usize, Option<usize>, usize)> = candidates
        .into_iter()
        .map(|(ei, bi, k)| (ei, bi, w.push_root(k)))
        .collect();
    let mut matched: Option<(usize, Option<usize>)> = None;
    for (ei, bi, r_ck) in rooted {
        let eq = unsafe { value_eq(w, w.get_root(r_ck), w.get_root(r_key)) };
        if w.has_exception() {
            w.pop_roots_to(cmark);
            return Err(());
        }
        if eq {
            matched = Some((ei, bi));
            break;
        }
    }
    w.pop_roots_to(cmark);

    let obj2 = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    if unsafe { (*obj2).epoch.load(Ordering::Relaxed) } != saved_epoch {
        unsafe { unlock_container(obj2) };
        return Err(());
    }
    Ok((obj2, matched.ok_or(first_insert_bucket)))
}

/// Speculatively collects hash-matching `(entry_key, entry_val)` candidates inside a
/// seqlock reader window for keys with custom `baml.ops.Equals` hooks.
unsafe fn map_collect_seqlock_candidates(
    map: *const MapObject,
    hash: u32,
    out: &mut Vec<(Value, Value)>,
) -> bool {
    out.clear();
    let len = unsafe { (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) };
    let used = unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Relaxed) }
        as usize;
    let (entries_ptr, index_opt) = unsafe { snapshot_map_backing(map) };
    if len == 0 {
        return true;
    }
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let entries_cap = unsafe {
        (&*entries_raw
            .add(bex2_abi::MAP_ENTRIES_CAPACITY_OFFSET)
            .cast::<AtomicU64>())
            .load(Ordering::Relaxed) as usize
    };
    if entries_cap == 0 {
        return false;
    }
    let records = unsafe { map_entries_records_ptr(entries_raw) };
    let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, entries_cap) };

    let Some(index_ptr) = index_opt else {
        let limit = used.min(entries_cap);
        for i in 0..limit {
            let entry_hash =
                unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
            if entry_hash == hash {
                let rec = unsafe { &*records.add(i) };
                out.push((rec.key.get_relaxed(), rec.value.get_relaxed()));
            }
        }
        return true;
    };

    let index_raw = index_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let slot_count = unsafe {
        (&*index_raw
            .add(bex2_abi::MAP_INDEX_SLOT_COUNT_OFFSET)
            .cast::<AtomicU64>())
            .load(Ordering::Relaxed) as usize
    };
    if slot_count < 2 || !slot_count.is_power_of_two() {
        return false;
    }
    let mask = slot_count - 1;
    let slots = unsafe { map_index_slots_ptr(index_raw) };
    let mut bucket = (hash as usize) & mask;
    for _ in 0..slot_count {
        let slot = unsafe { (&*slots.add(bucket).cast::<AtomicU64>()).load(Ordering::Acquire) };
        if slot == MAP_SLOT_EMPTY {
            return true;
        }
        if slot != MAP_SLOT_TOMBSTONE {
            let (slot_hash, entry_idx) = unpack_map_slot(slot);
            if slot_hash == hash {
                if entry_idx >= entries_cap {
                    return false;
                }
                let entry_hash = unsafe {
                    (&*hashes.add(entry_idx).cast::<AtomicU32>()).load(Ordering::Relaxed)
                };
                if entry_hash == hash {
                    let rec = unsafe { &*records.add(entry_idx) };
                    out.push((rec.key.get_relaxed(), rec.value.get_relaxed()));
                }
            }
        }
        bucket = (bucket + 1) & mask;
    }
    false
}

/// Epoch seqlock map lookup: zero atomic writes on uncontended reads,
/// safepoint-aware backoff on writer contention.
unsafe fn map_lookup_seqlock(
    worker: &mut OSWorker,
    r_map: usize,
    r_key: usize,
    hash: u32,
) -> Option<Value> {
    if unsafe { map_key_needs_custom_eq(worker.get_root(r_key), 0) } {
        loop {
            let mut candidates: Vec<(Value, Value)> = Vec::new();
            let mut spins: u32 = 0;
            let snapshot_epoch = loop {
                let map_ptr = value_as_raw_ptr(worker.get_root(r_map)).cast::<MapObject>();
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
                let ok = unsafe { map_collect_seqlock_candidates(map_ptr, hash, &mut candidates) };
                fence(Ordering::SeqCst);
                let f2 = flags_atom.load(Ordering::Acquire);
                let e2 = unsafe { (*map_ptr).epoch.load(Ordering::Relaxed) };
                if ok && (f2 & ObjectHeaderFlags::LOCKED.bits()) == 0 && e1 == e2 {
                    break e1;
                }
                spins = spins.wrapping_add(1);
                if spins < 16 {
                    std::hint::spin_loop();
                } else {
                    worker.poll_safepoint();
                    std::thread::yield_now();
                    spins = 0;
                }
            };
            if candidates.is_empty() {
                return None;
            }
            let cmark = worker.root_mark();
            let rooted: Vec<(usize, usize)> = candidates
                .into_iter()
                .map(|(k, v)| (worker.push_root(k), worker.push_root(v)))
                .collect();
            let mut restarted = false;
            for (r_ck, r_cv) in rooted {
                let eq = unsafe { value_eq(worker, worker.get_root(r_ck), worker.get_root(r_key)) };
                if worker.has_exception() {
                    worker.pop_roots_to(cmark);
                    return None;
                }
                let map_ptr = value_as_raw_ptr(worker.get_root(r_map)).cast::<MapObject>();
                let cur_epoch = unsafe { (*map_ptr).epoch.load(Ordering::Acquire) };
                if cur_epoch != snapshot_epoch {
                    restarted = true;
                    break;
                }
                if eq {
                    let found = worker.get_root(r_cv);
                    worker.pop_roots_to(cmark);
                    return Some(found);
                }
            }
            worker.pop_roots_to(cmark);
            if !restarted {
                return None;
            }
        }
    }

    let mut spins: u32 = 0;
    loop {
        let map_ptr = value_as_raw_ptr(worker.get_root(r_map)).cast::<MapObject>();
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
        let attempt = unsafe { map_probe_seqlock_attempt(worker, map_ptr, key, hash) };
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
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return 0;
    }
    let obj = value_as_raw_ptr(map).cast::<MapObject>();
    let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) };
    i64::from(len)
}

/// Returns `true` if `map` contains `key` (epoch seqlock read).
pub unsafe fn map_has(w: &mut OSWorker, map: Value, key: Value) -> bool {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return false;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(err) => {
            w.pop_roots_to(mark);
            w.throw_message(&err);
            return false;
        }
    };
    if w.has_exception() {
        w.pop_roots_to(mark);
        return false;
    }
    let found = unsafe { map_lookup_seqlock(w, r_map, r_key, hash).is_some() };
    w.pop_roots_to(mark);
    found
}

/// Looks up `key` in `map`, returning `Value::NULL` if absent (epoch seqlock read).
pub unsafe fn map_get_or_null(w: &mut OSWorker, map: Value, key: Value) -> Value {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(err) => {
            w.pop_roots_to(mark);
            w.throw_message(&err);
            return Value::NULL;
        }
    };
    if w.has_exception() {
        w.pop_roots_to(mark);
        return Value::NULL;
    }
    let val = unsafe { map_lookup_seqlock(w, r_map, r_key, hash).unwrap_or(Value::NULL) };
    w.pop_roots_to(mark);
    val
}

/// Looks up `key` in `map` via seqlock; throws an exception if absent or unhashable.
pub unsafe fn map_get(w: &mut OSWorker, map: Value, key: Value) -> Value {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        w.throw_message("TypeError: expected map");
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(err) => {
            w.pop_roots_to(mark);
            w.throw_message(&err);
            return Value::NULL;
        }
    };
    if w.has_exception() {
        w.pop_roots_to(mark);
        return Value::NULL;
    }
    if let Some(found) = unsafe { map_lookup_seqlock(w, r_map, r_key, hash) } {
        w.pop_roots_to(mark);
        return found;
    }
    if w.has_exception() {
        w.pop_roots_to(mark);
        return Value::NULL;
    }
    let cur_key = w.get_root(r_key);
    w.pop_roots_to(mark);
    let k_str =
        unsafe { format_value_to_string(w, cur_key) }.unwrap_or_else(|| "<key>".to_string());
    throw_map_key_not_found(w, &k_str);
    Value::NULL
}

/// Copies live entries from locked `map` into freshly pre-allocated `(new_entries, new_index)`
/// and installs them on `map` atomically (while caller holds `LOCKED`).
unsafe fn map_install_rehashed_locked(
    w: &OSWorker,
    map: *mut MapObject,
    new_entries: ThinPtr<MapEntriesObject>,
    new_index: Option<ThinPtr<MapIndexObject>>,
    new_cap: usize,
) {
    let no_gc = w.no_gc();
    unsafe {
        let old_entries = (*map).entries;
        let old_used = (*map).used as usize;
        let dst_raw = new_entries.addr().as_ptr().cast::<u8>();
        let dst_records = map_entries_records_ptr(dst_raw);
        let dst_hashes = map_entries_hashes_ptr_raw(dst_raw, new_cap);

        let (dst_slots_opt, mask_usize) = match new_index {
            Some(idx_ptr) => {
                let idx_raw = idx_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let slot_count = *idx_ptr.as_ref().slot_count() as usize;
                (Some(map_index_slots_ptr(idx_raw)), slot_count - 1)
            }
            None => (None, 0),
        };

        let mut new_used = 0usize;
        #[allow(clippy::cast_possible_truncation)]
        let old_cap = *old_entries.as_ref().capacity() as usize;
        if old_cap > 0 {
            let old_raw = old_entries.addr().as_ptr().cast::<u8>();
            let limit = old_used.min(old_cap);
            let src_records = map_entries_records_ptr(old_raw);
            let src_hashes = map_entries_hashes_ptr_raw(old_raw, old_cap);
            for i in 0..limit {
                let h = *src_hashes.add(i);
                if h == 0 {
                    continue;
                }
                let src_rec = &*src_records.add(i);
                let key = src_rec.key.get_relaxed();
                let val = src_rec.value.get_relaxed();
                let dst_rec = &*dst_records.add(new_used);
                w.heap().store_slot(no_gc, &dst_rec.key, key);
                w.heap().store_slot(no_gc, &dst_rec.value, val);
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
        publish_map_backing(w, map, new_entries, new_index);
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
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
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
    if w.has_exception() {
        w.pop_roots_to(mark);
        return;
    }

    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let entries_ptr = unsafe { (*obj).entries };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;

        // Case 1: uninitialized map (empty sentinel cap == 0) -> pre-allocate small entries (cap = 4, no index) outside lock.
        if cap == 0 {
            unsafe { unlock_container(obj) };
            let init_cap = 4usize;
            let new_entries = w.alloc_map_entries(init_cap);
            let r_entries = w
                .push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_entries.cast::<Object>()) });

            let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
            if unsafe { *(*obj).entries.as_ref().capacity() } == 0 {
                let ne_raw = value_as_raw_ptr(w.get_root(r_entries));
                let ne = unsafe {
                    ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(ne_raw.cast()))
                };
                unsafe {
                    map_install_rehashed_locked(w, obj, ne, None, init_cap);
                    unlock_map_bump_version(obj);
                }
            } else {
                unsafe { unlock_container(obj) };
            }
            w.pop_roots_to(r_entries);
            continue;
        }

        // Case 2: probe existing entries under lock (running custom `Equals` outside lock if needed).
        let Ok((obj, probe_res)) =
            (unsafe { map_probe_or_custom_eq_locked(w, r_map, r_key, hash, obj) })
        else {
            if w.has_exception() {
                w.pop_roots_to(mark);
                return;
            }
            continue;
        };
        let entries_ptr = unsafe { (*obj).entries };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
        let cur_key = w.get_root(r_key);
        match probe_res {
            Ok((existing_idx, _bucket)) => {
                let cur_val = w.get_root(r_val);
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                unsafe {
                    let rec = &*map_entries_records_ptr(entries_raw).add(existing_idx);
                    w.heap().store_slot(w.no_gc(), &rec.value, cur_val);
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
                    let r_entries = w.push_root(unsafe {
                        Value::object(TAG_OBJ_GENERIC, new_entries.cast::<Object>())
                    });
                    let r_index = if next_cap > SMALL_MAP_MAX_CAP {
                        let new_index = w.alloc_map_index((next_cap * 2).next_power_of_two());
                        Some(w.push_root(unsafe {
                            Value::object(TAG_OBJ_GENERIC, new_index.cast::<Object>())
                        }))
                    } else {
                        None
                    };

                    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
                    let cur_used = unsafe { (*obj).used } as usize;
                    let cur_live = unsafe { (*obj).len } as usize;
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { *(*obj).entries.as_ref().capacity() } as usize;
                    #[allow(clippy::cast_possible_truncation)]
                    let still_needs_rehash = match unsafe { (*obj).index } {
                        Some(idx_ptr) => {
                            let sc = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
                            cur_used >= cur_cap || (cur_used + 1) * 10 > sc * 7
                        }
                        None => cur_used >= cur_cap,
                    };

                    if still_needs_rehash && cur_live < next_cap {
                        let ne_raw = value_as_raw_ptr(w.get_root(r_entries));
                        let ne = unsafe {
                            ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                                ne_raw.cast(),
                            ))
                        };
                        let ni = r_index.map(|ri| {
                            let ni_raw = value_as_raw_ptr(w.get_root(ri));
                            unsafe {
                                ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(
                                    ni_raw.cast(),
                                ))
                            }
                        });
                        unsafe {
                            map_install_rehashed_locked(w, obj, ne, ni, next_cap);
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
                let no_gc = w.no_gc();
                unsafe {
                    let rec = &*map_entries_records_ptr(entries_raw).add(used);
                    let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
                    w.heap().store_slot(no_gc, &rec.key, cur_key);
                    w.heap().store_slot(no_gc, &rec.value, cur_val);
                    (&*hashes.add(used).cast::<AtomicU32>()).store(hash, Ordering::Release);
                    if let (Some(idx_ptr), Some(bucket)) = (index_opt, bucket_opt) {
                        fence(Ordering::Release);
                        let slots = map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>());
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
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        w.throw_message("TypeError: expected map for remove");
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(err) => {
            w.pop_roots_to(mark);
            w.throw_message(&err);
            return Value::NULL;
        }
    };
    if w.has_exception() {
        w.pop_roots_to(mark);
        return Value::NULL;
    }

    let removed = loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let entries_ptr = unsafe { (*obj).entries };
        if unsafe { (*obj).len } == 0 || unsafe { *entries_ptr.as_ref().capacity() } == 0 {
            unsafe { unlock_container(obj) };
            break Value::NULL;
        }

        let Ok((obj, probe_res)) =
            (unsafe { map_probe_or_custom_eq_locked(w, r_map, r_key, hash, obj) })
        else {
            if w.has_exception() {
                break Value::NULL;
            }
            continue;
        };
        let entries_ptr = unsafe { (*obj).entries };
        break match probe_res {
            Ok((entry_idx, bucket_opt)) => unsafe {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let cap = *entries_ptr.as_ref().capacity() as usize;
                let rec = &*map_entries_records_ptr(entries_raw).add(entry_idx);
                let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
                let old_val = rec.value.get_relaxed();
                (&*hashes.add(entry_idx).cast::<AtomicU32>()).store(0, Ordering::Release);
                let no_gc = w.no_gc();
                w.heap()
                    .store_immediate(no_gc, &rec.key, ImmediateValue::NULL);
                w.heap()
                    .store_immediate(no_gc, &rec.value, ImmediateValue::NULL);
                if let (Some(idx_ptr), Some(bucket)) = ((*obj).index, bucket_opt) {
                    let slots = map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>());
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
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return w.alloc_array_val(0, None);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let key_ty = Some(unsafe { (*obj).key_ty });

        let out = w.alloc_array_val(len, key_ty);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len } as usize;
        let dst_arr = value_as_raw_ptr(w.get_root(r_out)).cast::<ArrayObject>();
        let dst_st = unsafe { (*dst_arr).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let dst_cap = unsafe { *dst_st.as_ref().capacity() } as usize;

        if cur_len > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            let entries_ptr = (*cur_map).entries;
            #[allow(clippy::cast_possible_truncation)]
            let cap = *entries_ptr.as_ref().capacity() as usize;
            if cur_len > 0 && cap > 0 {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                let limit = ((*cur_map).used as usize).min(cap);
                let records = map_entries_records_ptr(entries_raw);
                let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
                let dst = array_storage_data_ptr(dst_st.addr().as_ptr().cast::<u8>());
                let no_gc = w.no_gc();
                let mut written = 0usize;
                for i in 0..limit {
                    if written >= dst_cap {
                        break;
                    }
                    if *hashes.add(i) != 0 {
                        let rec = &*records.add(i);
                        w.heap()
                            .store_slot(no_gc, &*dst.add(written), rec.key.get_relaxed());
                        written += 1;
                    }
                }
                publish_array_len_and_storage(w, dst_arr, written, dst_st);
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
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return w.alloc_array_val(0, None);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let val_ty = Some(unsafe { (*obj).value_ty });

        let out = w.alloc_array_val(len, val_ty);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len } as usize;
        let dst_arr = value_as_raw_ptr(w.get_root(r_out)).cast::<ArrayObject>();
        let dst_st = unsafe { (*dst_arr).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let dst_cap = unsafe { *dst_st.as_ref().capacity() } as usize;

        if cur_len > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            let entries_ptr = (*cur_map).entries;
            #[allow(clippy::cast_possible_truncation)]
            let cap = *entries_ptr.as_ref().capacity() as usize;
            if cur_len > 0 && cap > 0 {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                let limit = ((*cur_map).used as usize).min(cap);
                let records = map_entries_records_ptr(entries_raw);
                let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
                let dst = array_storage_data_ptr(dst_st.addr().as_ptr().cast::<u8>());
                let no_gc = w.no_gc();
                let mut written = 0usize;
                for i in 0..limit {
                    if written >= dst_cap {
                        break;
                    }
                    if *hashes.add(i) != 0 {
                        let rec = &*records.add(i);
                        w.heap()
                            .store_slot(no_gc, &*dst.add(written), rec.value.get_relaxed());
                        written += 1;
                    }
                }
                publish_array_len_and_storage(w, dst_arr, written, dst_st);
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
    if lhs.is_null() && rhs.is_null() {
        return true;
    }
    if lhs.is_omitted() && rhs.is_omitted() {
        return true;
    }
    if let (Some(a), Some(b)) = (lhs.as_boolean(), rhs.as_boolean()) {
        return a == b;
    }
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        return a == b;
    }
    if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        return a == b || (a.is_nan() && b.is_nan());
    }
    let (Some(ll), Some(rl)) = (unsafe { value_layout(lhs) }, unsafe { value_layout(rhs) }) else {
        return false;
    };

    if matches!(
        ll,
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice
    ) && matches!(
        rl,
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice
    ) {
        return unsafe { string_eq(lhs, rhs) };
    }
    if ll != rl {
        return false;
    }

    match ll {
        ObjectLayout::BigInt => unsafe { bigint_eq(lhs, rhs) },
        ObjectLayout::EnumVariant => {
            let a = value_as_raw_ptr(lhs).cast::<EnumVariantObject>();
            let b = value_as_raw_ptr(rhs).cast::<EnumVariantObject>();
            unsafe { (*a).owner == (*b).owner && (*a).index == (*b).index }
        }
        ObjectLayout::Type => {
            if value_raw_payload(lhs) == value_raw_payload(rhs) {
                return true;
            }
            let ta = unsafe { &*value_as_raw_ptr(lhs).cast::<TypeObject>() };
            let tb = unsafe { &*value_as_raw_ptr(rhs).cast::<TypeObject>() };
            let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
            baml_type::normalize::TypeContext::equivalent(&ctx, ta.ty.as_ty(), tb.ty.as_ty())
        }
        ObjectLayout::Instance => {
            let la_raw = value_as_raw_ptr(lhs);
            let rb_raw = value_as_raw_ptr(rhs);
            let la = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(la_raw.cast()))
            };
            let rb = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(rb_raw.cast()))
            };
            let ca = unsafe { *la.as_ref().class() };
            let cb = unsafe { *rb.as_ref().class() };
            let ca_ref = unsafe { ca.as_ref() };
            let eq_hook = unsafe { lookup_class_eq(ca_ref) };

            if value_raw_payload(lhs) == value_raw_payload(rhs) && eq_hook.is_none() {
                return true;
            }
            if ca != cb {
                return false;
            }

            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);

            if let Some(eq_fn) = eq_hook {
                let mut out = Value::NULL;
                let (lh, lp) = value_to_parts(w.get_root(rl));
                let (rh, rp) = value_to_parts(w.get_root(rr));
                let w_ptr = ptr::from_mut(w).cast::<c_void>();
                unsafe { eq_fn(w_ptr, lh, lp, rh, rp, &raw mut out) };
                w.pop_roots_to(mark);
                return out.as_boolean().unwrap_or(false);
            }

            let type_args = usize::from(*ca_ref.type_args());
            let field_count = usize::from(*ca_ref.field_count());
            for i in 0..field_count {
                let cur_l = value_as_raw_ptr(w.get_root(rl));
                let cur_r = value_as_raw_ptr(w.get_root(rr));
                let vl = unsafe { (*instance_slots_ptr(cur_l).add(type_args + i)).get_relaxed() };
                let vr = unsafe { (*instance_slots_ptr(cur_r).add(type_args + i)).get_relaxed() };
                if !unsafe { value_eq_depth(w, vl, vr, depth + 1) } {
                    w.pop_roots_to(mark);
                    return false;
                }
            }
            w.pop_roots_to(mark);
            true
        }
        ObjectLayout::Array => {
            if value_raw_payload(lhs) == value_raw_payload(rhs) {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let mut i = 0usize;
            loop {
                let cur_l = value_as_raw_ptr(w.get_root(rl)).cast::<ArrayObject>();
                let cur_r = value_as_raw_ptr(w.get_root(rr)).cast::<ArrayObject>();
                let (len_l, stl) = unsafe { snapshot_array_len_and_storage(cur_l) };
                let (len_r, str_) = unsafe { snapshot_array_len_and_storage(cur_r) };
                if len_l != len_r {
                    w.pop_roots_to(mark);
                    return false;
                }
                if i >= len_l {
                    break;
                }
                let dl = unsafe { array_storage_data_ptr(stl.addr().as_ptr().cast::<u8>()) };
                let dr = unsafe { array_storage_data_ptr(str_.addr().as_ptr().cast::<u8>()) };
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
        ObjectLayout::Map => {
            if value_raw_payload(lhs) == value_raw_payload(rhs) {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let cur_l = value_as_raw_ptr(w.get_root(rl)).cast::<MapObject>();
            let cur_r = value_as_raw_ptr(w.get_root(rr)).cast::<MapObject>();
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
            let (entries_ptr, _) = unsafe { snapshot_map_backing(cur_l) };
            let used = unsafe {
                (&*(&raw const (*cur_l).used).cast::<AtomicU32>()).load(Ordering::Acquire)
            } as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            if cap > 0 && used > 0 {
                let limit = used.min(cap);
                let r_entries = w.push_root(unsafe {
                    Value::object(TAG_OBJ_GENERIC, entries_ptr.cast::<Object>())
                });
                for i in 0..limit {
                    let cur_entries_raw = value_as_raw_ptr(w.get_root(r_entries));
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
                    let hashes = unsafe { map_entries_hashes_ptr_raw(cur_entries_raw, cur_cap) };
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec = unsafe { &*map_entries_records_ptr(cur_entries_raw).add(i) };
                    let entry_key = rec.key.get_relaxed();
                    let entry_val = rec.value.get_relaxed();
                    let r_ek = w.push_root(entry_key);
                    let r_ev = w.push_root(entry_val);
                    let Ok(hash) = (unsafe { hash_value(w, w.get_root(r_ek)) }) else {
                        w.pop_roots_to(mark);
                        return false;
                    };
                    if w.has_exception() {
                        w.pop_roots_to(mark);
                        return false;
                    }
                    let Some(other_val) = (unsafe { map_lookup_seqlock(w, rr, r_ek, hash) }) else {
                        w.pop_roots_to(mark);
                        return false;
                    };
                    if w.has_exception() {
                        w.pop_roots_to(mark);
                        return false;
                    }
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
        ObjectLayout::Tuple => {
            if value_raw_payload(lhs) == value_raw_payload(rhs) {
                return true;
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            let lt_raw = value_as_raw_ptr(lhs);
            let rt_raw = value_as_raw_ptr(rhs);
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
                let cur_l = value_as_raw_ptr(w.get_root(rl));
                let cur_r = value_as_raw_ptr(w.get_root(rr));
                let sl = unsafe { tuple_data_ptr(cur_l) };
                let sr = unsafe { tuple_data_ptr(cur_r) };
                let vl = unsafe { (*sl.add(i)).value };
                let vr = unsafe { (*sr.add(i)).value };
                if !unsafe { value_eq_depth(w, vl, vr, depth + 1) } {
                    w.pop_roots_to(mark);
                    return false;
                }
            }
            w.pop_roots_to(mark);
            true
        }
        ObjectLayout::Bytes => match (unsafe { read_bytes_slice(lhs) }, unsafe {
            read_bytes_slice(rhs)
        }) {
            (Some(sl), Some(sr)) => sl == sr,
            _ => false,
        },
        ObjectLayout::RustInstance => {
            let la_raw = value_as_raw_ptr(lhs);
            let rb_raw = value_as_raw_ptr(rhs);
            let la = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(la_raw.cast()))
            };
            let rb = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(rb_raw.cast()))
            };
            let ca = unsafe { *la.as_ref().class() };
            let cb = unsafe { *rb.as_ref().class() };
            let ca_ref = unsafe { ca.as_ref() };
            let eq_hook = unsafe { lookup_class_eq(ca_ref) };

            if value_raw_payload(lhs) == value_raw_payload(rhs) && eq_hook.is_none() {
                return true;
            }
            if ca != cb {
                return false;
            }
            if let Some(eq_fn) = eq_hook {
                let mark = w.root_mark();
                let rl = w.push_root(lhs);
                let rr = w.push_root(rhs);
                let mut out = Value::NULL;
                let (lh, lp) = value_to_parts(w.get_root(rl));
                let (rh, rp) = value_to_parts(w.get_root(rr));
                let w_ptr = ptr::from_mut(w).cast::<c_void>();
                unsafe { eq_fn(w_ptr, lh, lp, rh, rp, &raw mut out) };
                w.pop_roots_to(mark);
                return out.as_boolean().unwrap_or(false);
            }
            value_raw_payload(lhs) == value_raw_payload(rhs)
        }
        ObjectLayout::Future => {
            if value_raw_payload(lhs) == value_raw_payload(rhs) {
                return true;
            }
            let a = value_as_raw_ptr(lhs).cast::<FutureObject>();
            let b = value_as_raw_ptr(rhs).cast::<FutureObject>();
            let id_a = unsafe { (*a).identity_id.load(Ordering::Relaxed) };
            let id_b = unsafe { (*b).identity_id.load(Ordering::Relaxed) };
            id_a != 0 && id_a == id_b
        }
        ObjectLayout::RealizedFunction => {
            if value_raw_payload(lhs) == value_raw_payload(rhs) {
                return true;
            }
            let la = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(lhs).cast(),
                ))
            };
            let rb = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(rhs).cast(),
                ))
            };
            let (la_ref, rb_ref) = unsafe { (la.as_ref(), rb.as_ref()) };
            if la_ref.function() != rb_ref.function()
                || la_ref.type_args().len() != rb_ref.type_args().len()
            {
                return false;
            }
            let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
            la_ref
                .type_args()
                .iter()
                .zip(rb_ref.type_args().iter())
                .all(|(ta, tb)| {
                    let ta_ty = unsafe { &ta.as_ref().ty };
                    let tb_ty = unsafe { &tb.as_ref().ty };
                    baml_type::normalize::TypeContext::equivalent(
                        &ctx,
                        ta_ty.as_ty(),
                        tb_ty.as_ty(),
                    )
                })
        }
        ObjectLayout::BoundMethod => {
            if value_raw_payload(lhs) == value_raw_payload(rhs) {
                return true;
            }
            let la = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(lhs).cast(),
                ))
            };
            let rb = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(rhs).cast(),
                ))
            };
            let (la_ref, rb_ref) = unsafe { (la.as_ref(), rb.as_ref()) };
            if la_ref.function() != rb_ref.function()
                || la_ref.type_args().len() != rb_ref.type_args().len()
            {
                return false;
            }
            let recv_a = *la_ref.receiver();
            let recv_b = *rb_ref.receiver();
            let same_recv = if let (Some(fa), Some(fb)) = (recv_a.as_float(), recv_b.as_float()) {
                fa == fb || (fa.is_nan() && fb.is_nan())
            } else {
                value_to_parts(recv_a) == value_to_parts(recv_b)
            };
            if !same_recv {
                return false;
            }
            let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
            la_ref
                .type_args()
                .iter()
                .zip(rb_ref.type_args().iter())
                .all(|(ta, tb)| {
                    let ta_ty = unsafe { &ta.as_ref().ty };
                    let tb_ty = unsafe { &tb.as_ref().ty };
                    baml_type::normalize::TypeContext::equivalent(
                        &ctx,
                        ta_ty.as_ty(),
                        tb_ty.as_ty(),
                    )
                })
        }
        ObjectLayout::HostClosure => {
            let la = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(lhs).cast(),
                ))
            };
            let rb = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(rhs).cast(),
                ))
            };
            unsafe {
                ptr::eq(
                    &raw const **la.as_ref().handle(),
                    &raw const **rb.as_ref().handle(),
                )
            }
        }
        _ => value_raw_payload(lhs) == value_raw_payload(rhs),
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

#[inline]
const fn is_callable_layout(layout: ObjectLayout) -> bool {
    matches!(
        layout,
        ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure
    )
}

unsafe fn matches_class_head(val: Value, head: TypeHead) -> bool {
    let target_cls = unsafe { head.declaration().cast::<ClassObject>() };
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Instance) => {
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let inst_ref = unsafe { inst.as_ref() };
            *inst_ref.class() == target_cls
                || (head.type_tag().raw() != 0 && *inst_ref.type_tag() == head.type_tag())
        }
        Some(ObjectLayout::RustInstance) => {
            let raw = value_as_raw_ptr(val);
            let inst = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let inst_ref = unsafe { inst.as_ref() };
            *inst_ref.class() == target_cls
                || (head.type_tag().raw() != 0 && *inst_ref.type_tag() == head.type_tag())
        }
        _ => false,
    }
}

unsafe fn matches_enum_head(val: Value, head: TypeHead) -> bool {
    if unsafe { value_layout(val) } != Some(ObjectLayout::EnumVariant) {
        return false;
    }
    let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
    let target_enum = unsafe { head.declaration().cast::<EnumObject>() };
    unsafe {
        (*ev).owner == target_enum
            || (head.type_tag().raw() != 0 && (*ev).type_tag == head.type_tag())
    }
}

unsafe fn matches_literal(val: Value, lit: &Literal) -> bool {
    match lit {
        Literal::Int(n) => val.as_int() == Some(*n),
        Literal::Bool(b) => val.as_boolean() == Some(*b),
        Literal::String(s) => (unsafe { read_str(val) }) == Some(s.as_str()),
        Literal::Float(s) => val
            .as_float()
            .zip(s.parse::<f64>().ok())
            .is_some_and(|(a, b)| a == b),
        Literal::Bigint(expected) => {
            (unsafe { value_layout(val) }) == Some(ObjectLayout::BigInt)
                && unsafe { bigint_to_num(val) } == *expected
        }
    }
}

/// Runtime `val is ty` membership test.
///
/// Mirrors `bex_vm::type_match::value_is_member`: zero-allocation fast path for
/// primitives and non-generic nominals, and EVERY compound/generic/container/
/// interface/union/literal/alias test delegates to the single canonical algebra
/// (`baml_type::normalize::TypeContext::is_subtype` via `reflect::value_fits_ty`),
/// ensuring invariant lists/maps/tuples/generics and exact union/alias absorption.
pub(crate) unsafe fn is_type_realized(
    w: &mut OSWorker,
    val: Value,
    ty: &RealizedTy<TypeHead>,
    _depth: usize,
) -> bool {
    match ty {
        RealizedTy::Unknown => true,
        RealizedTy::Never | RealizedTy::Resource | RealizedTy::PromptAst => false,
        RealizedTy::Null => val.is_null(),
        RealizedTy::Bool => val.as_boolean().is_some(),
        RealizedTy::Int => val.as_int().is_some(),
        RealizedTy::Float => val.as_float().is_some(),
        RealizedTy::String => matches!(
            unsafe { value_layout(val) },
            Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice)
        ),
        RealizedTy::Uint8Array => (unsafe { value_layout(val) }) == Some(ObjectLayout::Bytes),
        RealizedTy::Bigint => (unsafe { value_layout(val) }) == Some(ObjectLayout::BigInt),
        RealizedTy::Type => (unsafe { value_layout(val) }) == Some(ObjectLayout::Type),
        RealizedTy::Class(head, args) if args.is_empty() => unsafe {
            matches_class_head(val, *head)
        },
        RealizedTy::Enum(head) => unsafe { matches_enum_head(val, *head) },
        RealizedTy::EnumVariant(head, variant_name) => {
            if !unsafe { matches_enum_head(val, *head) } {
                return false;
            }
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            (unsafe { &*(*ev).name }) == variant_name.as_str()
        }
        RealizedTy::Class(..)
        | RealizedTy::Interface(..)
        | RealizedTy::List(_)
        | RealizedTy::Map { .. }
        | RealizedTy::Tuple(_)
        | RealizedTy::Function { .. }
        | RealizedTy::Future(..)
        | RealizedTy::Union(_)
        | RealizedTy::Literal(..)
        | RealizedTy::TypeAlias(_) => crate::reflect::value_fits_ty(w, val, ty),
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
        TyTemplate::Bool => val.as_boolean().is_some(),
        TyTemplate::Int => val.as_int().is_some(),
        TyTemplate::Float => val.as_float().is_some(),
        TyTemplate::String => matches!(
            unsafe { value_layout(val) },
            Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice)
        ),
        TyTemplate::Uint8Array => (unsafe { value_layout(val) }) == Some(ObjectLayout::Bytes),
        TyTemplate::Bigint => (unsafe { value_layout(val) }) == Some(ObjectLayout::BigInt),
        TyTemplate::Type => (unsafe { value_layout(val) }) == Some(ObjectLayout::Type),
        TyTemplate::Function { .. } => {
            (unsafe { value_layout(val) }).is_some_and(is_callable_layout)
        }
        TyTemplate::Future(..) => (unsafe { value_layout(val) }) == Some(ObjectLayout::Future),
        TyTemplate::Class(head, _args) => unsafe { matches_class_head(val, *head) },
        TyTemplate::Enum(head) => unsafe { matches_enum_head(val, *head) },
        TyTemplate::EnumVariant(head, variant_name) => {
            if !unsafe { matches_enum_head(val, *head) } {
                return false;
            }
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            (unsafe { &*(*ev).name }) == variant_name.as_str()
        }
        TyTemplate::Interface(head, _args, _assoc) => {
            let iface = unsafe { head.declaration().cast::<InterfaceObject>() };
            unsafe {
                resolve_interface_rule_depth(w, val, iface, depth + 1).is_some()
                    || iface.as_ref().structural_default().is_some()
            }
        }
        TyTemplate::Union(members) => members
            .iter()
            .any(|m| unsafe { matches_ty_template_head(w, val, m, depth + 1) }),
        TyTemplate::List(elem_pat) => {
            if unsafe { value_layout(val) } != Some(ObjectLayout::Array) {
                return false;
            }
            if matches!(
                elem_pat.as_ref(),
                TyTemplate::TypeArgRef(_) | TyTemplate::Unknown
            ) {
                return true;
            }
            let arr = value_as_raw_ptr(val).cast::<ArrayObject>();
            let (len, st) = unsafe { snapshot_array_len_and_storage(arr) };
            if len == 0 {
                return true;
            }
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            for i in 0..len {
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if !unsafe { matches_ty_template_head(w, elem, elem_pat, depth + 1) } {
                    return false;
                }
            }
            true
        }
        TyTemplate::Map { key, value } => {
            if unsafe { value_layout(val) } != Some(ObjectLayout::Map) {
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
            let map = value_as_raw_ptr(val).cast::<MapObject>();
            let (entries_ptr, _) = unsafe { snapshot_map_backing(map) };
            let used =
                unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            if cap == 0 || used == 0 {
                return true;
            }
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
            if unsafe { value_layout(val) } != Some(ObjectLayout::Tuple) {
                return false;
            }
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            if len != elem_pats.len() {
                return false;
            }
            let slots = unsafe { tuple_data_ptr(raw) };
            for (i, elem_pat) in elem_pats.iter().enumerate() {
                let elem = unsafe { (*slots.add(i)).value };
                if !unsafe { matches_ty_template_head(w, elem, elem_pat, depth + 1) } {
                    return false;
                }
            }
            true
        }
        TyTemplate::Literal(lit, _) => unsafe { matches_literal(val, lit) },
        TyTemplate::TypeAlias(head) => {
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            unsafe { is_type_realized(w, val, &alias.definition, depth + 1) }
        }
        TyTemplate::AssociatedTypeProjection { .. }
        | TyTemplate::Resource
        | TyTemplate::PromptAst => false,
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

unsafe fn value_to_realized_ty_arg(val: Value) -> RealizedTy<TypeHead> {
    if unsafe { value_layout(val) } == Some(ObjectLayout::Type) {
        let ty_obj = value_as_raw_ptr(val).cast::<TypeObject>();
        unsafe { (*ty_obj).ty.clone() }
    } else {
        RealizedTy::Unknown
    }
}

/// Computes the concrete [`RealizedTy<TypeHead>`] of a runtime [`Value`]
/// without allocating on the GC heap.
unsafe fn value_concrete_realized_ty(val: Value) -> RealizedTy<TypeHead> {
    if val.is_null() {
        return RealizedTy::Null;
    }
    if val.as_boolean().is_some() {
        return RealizedTy::Bool;
    }
    if val.as_int().is_some() {
        return RealizedTy::Int;
    }
    if val.as_float().is_some() {
        return RealizedTy::Float;
    }
    if val.is_omitted() {
        return RealizedTy::Unknown;
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return RealizedTy::Unknown;
    };
    match layout {
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => {
            RealizedTy::String
        }
        ObjectLayout::Bytes => RealizedTy::Uint8Array,
        ObjectLayout::BigInt => RealizedTy::Bigint,
        ObjectLayout::Type => RealizedTy::Type,
        ObjectLayout::Future => {
            let fut = value_as_raw_ptr(val).cast::<bex2_heap_types::FutureObject>();
            unsafe { (*fut).ty }.map_or_else(
                || RealizedTy::Future(Box::new(RealizedTy::Unknown), Box::new(RealizedTy::Never)),
                |ptr| unsafe { ptr.as_ref().ty.clone() },
            )
        }
        ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::HostClosure => RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(RealizedTy::Unknown),
            throws: Box::new(RealizedTy::Never),
        },
        ObjectLayout::EnumVariant => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            let owner = unsafe { (*ev).owner };
            let owner_ref = unsafe { owner.as_ref() };
            let head = unsafe { TypeHead::new(*owner_ref.type_tag(), owner.cast::<Object>()) };
            RealizedTy::Enum(head)
        }
        ObjectLayout::Instance => {
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let inst_ref = unsafe { inst.as_ref() };
            let cls = *inst_ref.class();
            let cls_ref = unsafe { cls.as_ref() };
            let head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls.cast::<Object>()) };
            let ta_count = usize::from(*inst_ref.type_args());
            let mut args = Vec::with_capacity(ta_count);
            let slots = unsafe { instance_slots_ptr(raw) };
            for i in 0..ta_count {
                let tv = unsafe { (*slots.add(i)).get_relaxed() };
                args.push(unsafe { value_to_realized_ty_arg(tv) });
            }
            RealizedTy::Class(head, args.into_boxed_slice())
        }
        ObjectLayout::RustInstance => {
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let ri_ref = unsafe { ri.as_ref() };
            let cls = *ri_ref.class();
            let cls_ref = unsafe { cls.as_ref() };
            let head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls.cast::<Object>()) };
            let args: Box<[RealizedTy<TypeHead>]> = ri_ref
                .slots()
                .iter()
                .map(|&tp| unsafe { tp.as_ref().ty.clone() })
                .collect();
            RealizedTy::Class(head, args)
        }
        ObjectLayout::Array => {
            let arr = value_as_raw_ptr(val).cast::<ArrayObject>();
            let elem_ty = unsafe { (*arr).ty.as_ref().ty.clone() };
            RealizedTy::List(Box::new(elem_ty))
        }
        ObjectLayout::Map => {
            let map = value_as_raw_ptr(val).cast::<MapObject>();
            let key_ty = unsafe { (*map).key_ty.as_ref().ty.clone() };
            let val_ty = unsafe { (*map).value_ty.as_ref().ty.clone() };
            RealizedTy::Map {
                key: Box::new(key_ty),
                value: Box::new(val_ty),
            }
        }
        ObjectLayout::Tuple => {
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let slots = unsafe { tuple_data_ptr(raw) };
            let mut elems = Vec::with_capacity(len);
            for i in 0..len {
                let ty = unsafe { (*slots.add(i)).ty.as_ref().ty.clone() };
                elems.push(ty);
            }
            RealizedTy::Tuple(elems.into_boxed_slice())
        }
        _ => RealizedTy::Unknown,
    }
}

fn max_type_arg_slot_in_template_head(pat: &TyTemplate<TypeHead>) -> usize {
    match pat {
        TyTemplate::TypeArgRef(slot) => (*slot as usize) + 1,
        TyTemplate::Class(_, args) | TyTemplate::Interface(_, args, _) => args
            .iter()
            .map(max_type_arg_slot_in_template_head)
            .max()
            .unwrap_or(0),
        TyTemplate::List(inner) => max_type_arg_slot_in_template_head(inner),
        TyTemplate::Map { key, value } => {
            max_type_arg_slot_in_template_head(key).max(max_type_arg_slot_in_template_head(value))
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => elems
            .iter()
            .map(max_type_arg_slot_in_template_head)
            .max()
            .unwrap_or(0),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => params
            .iter()
            .map(|p| max_type_arg_slot_in_template_head(&p.ty))
            .max()
            .unwrap_or(0)
            .max(max_type_arg_slot_in_template_head(ret))
            .max(max_type_arg_slot_in_template_head(throws)),
        TyTemplate::Future(ok, err) => {
            max_type_arg_slot_in_template_head(ok).max(max_type_arg_slot_in_template_head(err))
        }
        _ => 0,
    }
}

fn unify_realized_ty_against_template(
    concrete: &RealizedTy<TypeHead>,
    pat: &TyTemplate<TypeHead>,
    bindings: &mut [Option<RealizedTy<TypeHead>>],
) {
    match (concrete, pat) {
        (_, TyTemplate::TypeArgRef(slot)) => {
            let idx = *slot as usize;
            if idx < bindings.len() && bindings[idx].is_none() {
                bindings[idx] = Some(concrete.clone());
            }
        }
        (RealizedTy::Class(ch, cargs), TyTemplate::Class(ph, pargs))
            if ch.type_tag() == ph.type_tag() =>
        {
            for (c, p) in cargs.iter().zip(pargs.iter()) {
                unify_realized_ty_against_template(c, p, bindings);
            }
        }
        (RealizedTy::Interface(ch, cargs, _), TyTemplate::Interface(ph, pargs, _))
            if ch.type_tag() == ph.type_tag() =>
        {
            for (c, p) in cargs.iter().zip(pargs.iter()) {
                unify_realized_ty_against_template(c, p, bindings);
            }
        }
        (RealizedTy::List(c_inner), TyTemplate::List(p_inner)) => {
            unify_realized_ty_against_template(c_inner, p_inner, bindings);
        }
        (RealizedTy::Map { key: ck, value: cv }, TyTemplate::Map { key: pk, value: pv }) => {
            unify_realized_ty_against_template(ck, pk, bindings);
            unify_realized_ty_against_template(cv, pv, bindings);
        }
        (RealizedTy::Tuple(celems), TyTemplate::Tuple(pelems)) if celems.len() == pelems.len() => {
            for (c, p) in celems.iter().zip(pelems.iter()) {
                unify_realized_ty_against_template(c, p, bindings);
            }
        }
        _ => {}
    }
}

#[inline]
unsafe fn type_obj_val(ptr: ThinPtr<TypeObject>) -> Value {
    unsafe { Value::object(TAG_OBJ_TYPE, ptr.cast::<Object>()) }
}

/// Returns a permanently-live sentinel `TypeObject` value for primitive receivers
/// (`null`, `bool`, `int`, `float`, `string`, `uint8array`, `bigint`, `type`) without
/// cloning or heap allocation.
#[inline]
unsafe fn sentinel_type_val_for_value(
    sentinels: &bex2_heap::Sentinels,
    val: Value,
) -> Option<Value> {
    if val.is_null() {
        return Some(unsafe { type_obj_val(sentinels.null_type) });
    }
    if val.as_boolean().is_some() {
        return Some(unsafe { type_obj_val(sentinels.bool_type) });
    }
    if val.as_int().is_some() {
        return Some(unsafe { type_obj_val(sentinels.int_type) });
    }
    if val.as_float().is_some() {
        return Some(unsafe { type_obj_val(sentinels.float_type) });
    }
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice) => {
            Some(unsafe { type_obj_val(sentinels.string_type) })
        }
        Some(ObjectLayout::Bytes) => Some(unsafe { type_obj_val(sentinels.uint8array_type) }),
        Some(ObjectLayout::BigInt) => Some(unsafe { type_obj_val(sentinels.bigint_type) }),
        Some(ObjectLayout::Type) => Some(unsafe { type_obj_val(sentinels.type_type) }),
        _ => None,
    }
}

/// Returns a permanently-live sentinel `TypeObject` pointer for primitive or `Unknown`
/// `RealizedTy`s so dynamic `alloc_type` is avoided even on compound fallback bindings.
#[inline]
fn sentinel_type_ptr_for_realized(
    sentinels: &bex2_heap::Sentinels,
    ty: &RealizedTy<TypeHead>,
) -> Option<ThinPtr<TypeObject>> {
    match ty {
        RealizedTy::Unknown => Some(sentinels.unknown_type),
        RealizedTy::Null => Some(sentinels.null_type),
        RealizedTy::Bool => Some(sentinels.bool_type),
        RealizedTy::Int => Some(sentinels.int_type),
        RealizedTy::Float => Some(sentinels.float_type),
        RealizedTy::String => Some(sentinels.string_type),
        RealizedTy::Uint8Array => Some(sentinels.uint8array_type),
        RealizedTy::Bigint => Some(sentinels.bigint_type),
        RealizedTy::Type => Some(sentinels.type_type),
        _ => None,
    }
}

/// Attempts to bind EVERY `TyTemplate::TypeArgRef(slot)` in `pat` directly from
/// existing `ThinPtr<TypeObject>`s already stored on `receiver` (or permanent
/// primitive sentinels), performing ZERO `RealizedTy` clones and ZERO allocations.
///
/// Returns `true` when all bound slots in `pat` were directly resolved without
/// needing `value_concrete_realized_ty` + `alloc_type`; returns `false` for nested
/// compound patterns (e.g. `Box<A[]>`) that require structural unification.
unsafe fn bind_direct_type_objs_from_receiver(
    sentinels: &bex2_heap::Sentinels,
    receiver: Value,
    pat: &TyTemplate<TypeHead>,
    out: &mut [Option<Value>],
) -> bool {
    match pat {
        TyTemplate::TypeArgRef(slot) => {
            let idx = *slot as usize;
            let Some(tv) = (unsafe { sentinel_type_val_for_value(sentinels, receiver) }) else {
                return false;
            };
            if idx < out.len() && out[idx].is_none() {
                out[idx] = Some(tv);
            }
            true
        }
        TyTemplate::List(inner) => {
            if unsafe { value_layout(receiver) } != Some(ObjectLayout::Array) {
                return max_type_arg_slot_in_template_head(inner) == 0;
            }
            match inner.as_ref() {
                TyTemplate::TypeArgRef(slot) => {
                    let idx = *slot as usize;
                    if idx < out.len() && out[idx].is_none() {
                        let arr = value_as_raw_ptr(receiver).cast::<ArrayObject>();
                        out[idx] = Some(unsafe { type_obj_val((*arr).ty) });
                    }
                    true
                }
                other => max_type_arg_slot_in_template_head(other) == 0,
            }
        }
        TyTemplate::Map { key, value } => {
            if unsafe { value_layout(receiver) } != Some(ObjectLayout::Map) {
                return max_type_arg_slot_in_template_head(key) == 0
                    && max_type_arg_slot_in_template_head(value) == 0;
            }
            let map = value_as_raw_ptr(receiver).cast::<MapObject>();
            let key_ok = match key.as_ref() {
                TyTemplate::TypeArgRef(slot) => {
                    let idx = *slot as usize;
                    if idx < out.len() && out[idx].is_none() {
                        out[idx] = Some(unsafe { type_obj_val((*map).key_ty) });
                    }
                    true
                }
                other => max_type_arg_slot_in_template_head(other) == 0,
            };
            if !key_ok {
                return false;
            }
            match value.as_ref() {
                TyTemplate::TypeArgRef(slot) => {
                    let idx = *slot as usize;
                    if idx < out.len() && out[idx].is_none() {
                        out[idx] = Some(unsafe { type_obj_val((*map).value_ty) });
                    }
                    true
                }
                other => max_type_arg_slot_in_template_head(other) == 0,
            }
        }
        TyTemplate::Class(ph, pargs) => match unsafe { value_layout(receiver) } {
            Some(ObjectLayout::Instance) => {
                let raw = value_as_raw_ptr(receiver);
                let inst = unsafe {
                    ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let inst_ref = unsafe { inst.as_ref() };
                let cls = *inst_ref.class();
                let target_cls = unsafe { ph.declaration().cast::<ClassObject>() };
                if cls != target_cls
                    && !(ph.type_tag().raw() != 0 && *inst_ref.type_tag() == ph.type_tag())
                {
                    return pargs
                        .iter()
                        .all(|p| max_type_arg_slot_in_template_head(p) == 0);
                }
                let ta_count = usize::from(*inst_ref.type_args());
                let slots = unsafe { instance_slots_ptr(raw) };
                for (i, p) in pargs.iter().enumerate() {
                    match p {
                        TyTemplate::TypeArgRef(slot) => {
                            if i >= ta_count {
                                return false;
                            }
                            let tv = unsafe { (*slots.add(i)).get_relaxed() };
                            if unsafe { value_layout(tv) } != Some(ObjectLayout::Type) {
                                return false;
                            }
                            let idx = *slot as usize;
                            if idx < out.len() && out[idx].is_none() {
                                out[idx] = Some(tv);
                            }
                        }
                        other => {
                            if max_type_arg_slot_in_template_head(other) != 0 {
                                return false;
                            }
                        }
                    }
                }
                true
            }
            Some(ObjectLayout::RustInstance) => {
                let raw = value_as_raw_ptr(receiver);
                let ri = unsafe {
                    ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let ri_ref = unsafe { ri.as_ref() };
                let cls = *ri_ref.class();
                let target_cls = unsafe { ph.declaration().cast::<ClassObject>() };
                if cls != target_cls
                    && !(ph.type_tag().raw() != 0 && *ri_ref.type_tag() == ph.type_tag())
                {
                    return pargs
                        .iter()
                        .all(|p| max_type_arg_slot_in_template_head(p) == 0);
                }
                let slots = ri_ref.slots();
                for (i, p) in pargs.iter().enumerate() {
                    match p {
                        TyTemplate::TypeArgRef(slot) => {
                            let Some(&tp) = slots.get(i) else {
                                return false;
                            };
                            let idx = *slot as usize;
                            if idx < out.len() && out[idx].is_none() {
                                out[idx] = Some(unsafe { type_obj_val(tp) });
                            }
                        }
                        other => {
                            if max_type_arg_slot_in_template_head(other) != 0 {
                                return false;
                            }
                        }
                    }
                }
                true
            }
            _ => pargs
                .iter()
                .all(|p| max_type_arg_slot_in_template_head(p) == 0),
        },
        TyTemplate::Tuple(pelems) => {
            if unsafe { value_layout(receiver) } != Some(ObjectLayout::Tuple) {
                return pelems
                    .iter()
                    .all(|p| max_type_arg_slot_in_template_head(p) == 0);
            }
            let raw = value_as_raw_ptr(receiver);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            if len != pelems.len() {
                return pelems
                    .iter()
                    .all(|p| max_type_arg_slot_in_template_head(p) == 0);
            }
            let slots = unsafe { tuple_data_ptr(raw) };
            for (i, p) in pelems.iter().enumerate() {
                match p {
                    TyTemplate::TypeArgRef(slot) => {
                        let idx = *slot as usize;
                        if idx < out.len() && out[idx].is_none() {
                            out[idx] = Some(unsafe { type_obj_val((*slots.add(i)).ty) });
                        }
                    }
                    other => {
                        if max_type_arg_slot_in_template_head(other) != 0 {
                            return false;
                        }
                    }
                }
            }
            true
        }
        other => max_type_arg_slot_in_template_head(other) == 0,
    }
}

/// Resolves the [`TrampolineFn`] pointer AND unified leading `frame_type_args`
/// for an interface virtual call without invoking it, keeping zero Rust frames
/// on `BexTaskStack` when the target method suspends or migrates across `OSWorker`s.
///
/// Mirrors `bex_vm`'s `implementation_method` / `seed_frame_type_args`:
/// - When dispatching to an **interface default method** (`rule.methods[method_idx]` is `None`),
///   fills `out_type_args[0] = TypeObject(concrete_ty(receiver))` (`Self`) and
///   `out_type_args[1..1 + n_iface_args] = iface_type_args[0..n_iface_args]`.
/// - When dispatching to a **concrete impl method**, binds existing `TypeObject`s directly
///   from `receiver` (zero clones / zero allocs), falling back to structural unification of
///   `concrete_ty(receiver)` against `rule.for_ty_pattern` only for nested compound patterns.
///
/// Returns null (with `w.has_exception() == true`) if no implementation exists.
#[allow(clippy::too_many_arguments)]
pub unsafe fn resolve_virtual_trampoline(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    iface_type_args: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    out_type_args: *mut Value,
    type_arg_cap: usize,
    out_n_frame: *mut usize,
) -> *const c_void {
    if !out_n_frame.is_null() {
        unsafe { *out_n_frame = 0 };
    }
    let Some(iface_ptr) = iface else {
        w.throw_message(&format!(
            "VirtualCallError: no implementation of `<null>` method #{method_idx}"
        ));
        return ptr::null();
    };
    let idx = method_idx as usize;
    let iface_ref = unsafe { iface_ptr.as_ref() };

    let resolved: Option<(*const u8, bool, *const ImplRuleObject)> =
        if let Some(rule_ptr) = unsafe { resolve_interface_rule(w, receiver, iface_ptr) } {
            let rule = unsafe { &*rule_ptr };
            let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
            let rule_fn = rule_methods
                .get(idx)
                .and_then(Option::as_ref)
                .map(|m| unsafe { m.function.as_ref().entry.as_ptr().as_ptr().cast_const() });

            if let Some(p) = rule_fn {
                Some((p, false, rule_ptr))
            } else {
                iface_ref
                    .methods()
                    .get(idx)
                    .and_then(|m| m.default_fn)
                    .map(|f| {
                        let p = unsafe { f.as_ref().entry.as_ptr().as_ptr().cast_const() };
                        (p, true, rule_ptr)
                    })
            }
        } else if iface_ref.structural_default().is_some() {
            iface_ref
                .methods()
                .get(idx)
                .and_then(|m| m.default_fn)
                .map(|f| {
                    let p = unsafe { f.as_ref().entry.as_ptr().as_ptr().cast_const() };
                    (p, true, ptr::null())
                })
        } else {
            None
        };

    let Some((fn_ptr, is_default, rule_ptr)) = resolved else {
        let iface_name: &str = iface_ref.name();
        w.throw_message(&format!(
            "VirtualCallError: no implementation of `{iface_name}` method #{method_idx}"
        ));
        return ptr::null();
    };

    if is_default {
        let effective_iface_args = if iface_type_args.is_null() {
            0
        } else {
            n_iface_args
        };
        let n_frame = (1 + effective_iface_args).min(type_arg_cap);
        if n_frame > 0 && !out_type_args.is_null() {
            // Fast path: primitive receiver uses permanent sentinel `TypeObject` (zero allocs).
            if let Some(self_ty_val) =
                unsafe { sentinel_type_val_for_value(w.sentinels(), receiver) }
            {
                unsafe { *out_type_args = self_ty_val };
                for i in 1..n_frame {
                    let tv = unsafe { *iface_type_args.add(i - 1) };
                    unsafe { *out_type_args.add(i) = tv };
                }
                if !out_n_frame.is_null() {
                    unsafe { *out_n_frame = n_frame };
                }
            } else {
                // Extract concrete `Self` before any GC allocation, and root caller-supplied
                // `iface_type_args` across `w.alloc_type(...)`.
                let self_ty = unsafe { value_concrete_realized_ty(receiver) };
                if let Some(sentinel_ptr) = sentinel_type_ptr_for_realized(w.sentinels(), &self_ty)
                {
                    unsafe { *out_type_args = type_obj_val(sentinel_ptr) };
                    for i in 1..n_frame {
                        let tv = unsafe { *iface_type_args.add(i - 1) };
                        unsafe { *out_type_args.add(i) = tv };
                    }
                    if !out_n_frame.is_null() {
                        unsafe { *out_n_frame = n_frame };
                    }
                } else {
                    let root_mark = w.root_mark();
                    for i in 0..effective_iface_args {
                        let tv = unsafe { *iface_type_args.add(i) };
                        w.push_root(tv);
                    }
                    let ptr = w.alloc_type(None, self_ty);
                    let self_ty_val = unsafe { type_obj_val(ptr) };
                    unsafe { *out_type_args = self_ty_val };
                    for i in 1..n_frame {
                        let tv = w.get_root(root_mark + (i - 1));
                        unsafe { *out_type_args.add(i) = tv };
                    }
                    w.pop_roots_to(root_mark);
                    if !out_n_frame.is_null() {
                        unsafe { *out_n_frame = n_frame };
                    }
                }
            }
        }
    } else {
        let rule = unsafe { &*rule_ptr };
        let rule_iface_args = unsafe { rule.interface_args.as_slice_unchecked() };
        let n_bound = max_type_arg_slot_in_template_head(&rule.for_ty_pattern).max(
            rule_iface_args
                .iter()
                .map(max_type_arg_slot_in_template_head)
                .max()
                .unwrap_or(0),
        );
        if n_bound > 0 {
            let n_frame = n_bound.min(type_arg_cap);
            if n_frame > 0 && !out_type_args.is_null() {
                let effective_iface_args = if iface_type_args.is_null() {
                    0
                } else {
                    n_iface_args
                };
                let mut stack_direct = [None::<Value>; 16];
                let mut heap_direct: Vec<Option<Value>>;
                let direct: &mut [Option<Value>] = if n_bound <= stack_direct.len() {
                    &mut stack_direct[..n_bound]
                } else {
                    heap_direct = vec![None; n_bound];
                    &mut heap_direct[..]
                };

                let mut direct_ok = unsafe {
                    bind_direct_type_objs_from_receiver(
                        w.sentinels(),
                        receiver,
                        &rule.for_ty_pattern,
                        direct,
                    )
                };
                if direct_ok {
                    for (i, pat) in rule_iface_args.iter().enumerate() {
                        if i >= effective_iface_args {
                            break;
                        }
                        if let TyTemplate::TypeArgRef(slot) = pat {
                            let idx = *slot as usize;
                            if idx < direct.len() && direct[idx].is_none() {
                                direct[idx] = Some(unsafe { *iface_type_args.add(i) });
                            }
                        } else if max_type_arg_slot_in_template_head(pat) > 0 {
                            direct_ok = false;
                            break;
                        }
                    }
                }

                if direct_ok {
                    let unknown_val = unsafe { type_obj_val(w.sentinels().unknown_type) };
                    for (i, slot) in direct.iter().take(n_frame).enumerate() {
                        unsafe { *out_type_args.add(i) = slot.unwrap_or(unknown_val) };
                    }
                    if !out_n_frame.is_null() {
                        unsafe { *out_n_frame = n_frame };
                    }
                } else {
                    let concrete_ty = unsafe { value_concrete_realized_ty(receiver) };
                    let mut bindings: Vec<Option<RealizedTy<TypeHead>>> = vec![None; n_bound];
                    unify_realized_ty_against_template(
                        &concrete_ty,
                        &rule.for_ty_pattern,
                        &mut bindings,
                    );
                    for (i, pat) in rule_iface_args.iter().enumerate() {
                        if i >= effective_iface_args {
                            break;
                        }
                        let tv = unsafe { *iface_type_args.add(i) };
                        if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
                            let ty_obj = unsafe { &*value_as_raw_ptr(tv).cast::<TypeObject>() };
                            unify_realized_ty_against_template(&ty_obj.ty, pat, &mut bindings);
                        }
                    }

                    let root_mark = w.root_mark();
                    let unknown_val = unsafe { type_obj_val(w.sentinels().unknown_type) };
                    for slot in bindings.into_iter().take(n_frame) {
                        let tv = match slot {
                            None => unknown_val,
                            Some(ty) => {
                                if let Some(sp) = sentinel_type_ptr_for_realized(w.sentinels(), &ty)
                                {
                                    unsafe { type_obj_val(sp) }
                                } else {
                                    let ptr = w.alloc_type(None, ty);
                                    unsafe { type_obj_val(ptr) }
                                }
                            }
                        };
                        w.push_root(tv);
                    }
                    for i in 0..n_frame {
                        let tv = w.get_root(root_mark + i);
                        unsafe { *out_type_args.add(i) = tv };
                    }
                    w.pop_roots_to(root_mark);
                    if !out_n_frame.is_null() {
                        unsafe { *out_n_frame = n_frame };
                    }
                }
            }
        }
    }

    fn_ptr.cast::<c_void>()
}

/// Dispatches an interface method call on `receiver` via `iface`'s implementation rules,
/// rooting every non-`OMITTED` entry in the argument and type-argument buffers across GC.
pub unsafe fn virtual_call(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    method_idx: u32,
    args: &[Value],
) -> Value {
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

    let mut frame_type_args = [Value::NULL; 16];
    let mut n_frame = 0usize;
    let cur_recv = full_args[0];
    let fn_ptr = unsafe {
        resolve_virtual_trampoline(
            w,
            cur_recv,
            iface,
            ptr::null(),
            0,
            method_idx,
            frame_type_args.as_mut_ptr(),
            frame_type_args.len(),
            &raw mut n_frame,
        )
    };
    if fn_ptr.is_null() {
        w.pop_external_roots_to(ext_mark);
        drop(full_args);
        return Value::NULL;
    }

    let ta_base = frame_type_args.as_mut_ptr();
    for i in 0..n_frame {
        let slot_ptr = unsafe { ta_base.add(i) };
        unsafe { w.push_external_value_root(slot_ptr) };
    }

    let args_ptr = base.cast_const();
    let ta_ptr = if n_frame > 0 {
        ta_base.cast_const()
    } else {
        ptr::null()
    };
    let mut out = Value::NULL;
    let trampoline: TrampolineFn = unsafe { std::mem::transmute(fn_ptr) };
    let w_ptr = ptr::from_mut(w).cast::<c_void>();
    unsafe { trampoline(w_ptr, args_ptr, args_len, &raw mut out, ta_ptr, n_frame) };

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
    if unsafe { value_layout(receiver) } != Some(ObjectLayout::Instance) {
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
    let raw = value_as_raw_ptr(receiver);
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let slot_count = usize::from(*inst_ref.type_args()) + usize::from(*inst_ref.fields());
    if slot_idx >= slot_count {
        w.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
        return Value::NULL;
    }
    unsafe { (*instance_slots_ptr(raw).add(slot_idx)).get_relaxed() }
}

/// Writes an interface field on `receiver` via `iface`'s rule `field_links`.
pub unsafe fn virtual_field_set(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    field_idx: u32,
    val: Value,
) {
    if unsafe { value_layout(receiver) } != Some(ObjectLayout::Instance) {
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
    let raw = value_as_raw_ptr(receiver);
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let slot_count = usize::from(*inst_ref.type_args()) + usize::from(*inst_ref.fields());
    if slot_idx >= slot_count {
        w.throw_message("VirtualFieldError: resolved slot index out of instance bounds");
        return;
    }
    w.heap().store_slot(
        w.no_gc(),
        unsafe { &*instance_slots_ptr(raw).add(slot_idx) },
        val,
    );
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
            value_from_parts(a_hdr, a_pay),
            value_from_parts(b_hdr, b_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Returns the UTF-8 character count of a BAML string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_len(val_hdr: usize, val_pay: usize) -> i64 {
    unsafe { string_len(value_from_parts(val_hdr, val_pay)) }
}

/// Returns the UTF-8 byte length of a BAML string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_byte_len(val_hdr: usize, val_pay: usize) -> i64 {
    unsafe { string_byte_len(value_from_parts(val_hdr, val_pay)) }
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
    let val = unsafe { string_slice(&mut *worker, value_from_parts(val_hdr, val_pay), start, end) };
    if !out.is_null() {
        unsafe { *out = val };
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
    let val = unsafe { string_chars(&mut *worker, value_from_parts(val_hdr, val_pay)) };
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
            value_from_parts(a_hdr, a_pay),
            value_from_parts(b_hdr, b_pay),
        )
    }
}

/// Lexicographically compares two BAML strings, returning `-1` (`a < b`), `0` (`==`), or `1` (`>`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_cmp(
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
) -> i64 {
    let sa = unsafe { read_str(value_from_parts(a_hdr, a_pay)) }.unwrap_or("");
    let sb = unsafe { read_str(value_from_parts(b_hdr, b_pay)) }.unwrap_or("");
    match sa.cmp(sb) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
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
    let res = match unsafe { format_value_to_string(w, value_from_parts(val_hdr, val_pay)) } {
        Some(s) => w.alloc_string_val(&s),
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
    let res = match unsafe { format_value_to_string_default(w, value_from_parts(val_hdr, val_pay)) }
    {
        Some(s) => w.alloc_string_val(&s),
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Returns the length of an `ArrayObject`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_len(arr_hdr: usize, arr_pay: usize) -> i64 {
    unsafe { array_len(value_from_parts(arr_hdr, arr_pay)) }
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
    let val = unsafe { array_get(&mut *worker, value_from_parts(arr_hdr, arr_pay), index) };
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
            value_from_parts(arr_hdr, arr_pay),
            index,
            value_from_parts(val_hdr, val_pay),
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
            value_from_parts(arr_hdr, arr_pay),
            value_from_parts(val_hdr, val_pay),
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
    let val = unsafe { array_pop(&mut *worker, value_from_parts(arr_hdr, arr_pay)) };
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
        array_clear(&mut *worker, value_from_parts(arr_hdr, arr_pay));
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
    let val = unsafe { array_slice(&mut *worker, value_from_parts(arr_hdr, arr_pay), start, end) };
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
            value_from_parts(arr_hdr, arr_pay),
            value_from_parts(sep_hdr, sep_pay),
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
    let val = unsafe { array_reverse(&mut *worker, value_from_parts(arr_hdr, arr_pay)) };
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
            value_from_parts(a_hdr, a_pay),
            value_from_parts(b_hdr, b_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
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
            value_from_parts(map_hdr, map_pay),
            value_from_parts(key_hdr, key_pay),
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
            value_from_parts(map_hdr, map_pay),
            value_from_parts(key_hdr, key_pay),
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
            value_from_parts(map_hdr, map_pay),
            value_from_parts(key_hdr, key_pay),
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
            value_from_parts(map_hdr, map_pay),
            value_from_parts(key_hdr, key_pay),
            value_from_parts(val_hdr, val_pay),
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
            value_from_parts(map_hdr, map_pay),
            value_from_parts(key_hdr, key_pay),
        )
    };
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
            value_from_parts(lhs_hdr, lhs_pay),
            value_from_parts(rhs_hdr, rhs_pay),
        )
    }
}

/// Full BAML truthiness matching `bex_vm::BexVm::is_truthy`:
/// - Falsy: `false`, `null`, `omitted`, `0`, `0n`, `±0.0`, empty string, empty array,
///   empty map, empty `uint8array`.
/// - Truthy: everything else (including `NaN`, instances, enum variants, tuples,
///   closures, futures, and non-empty strings/collections).
pub unsafe fn is_truthy(mut val: Value) -> bool {
    for _ in 0..MAX_RECURSION_DEPTH {
        if val.is_null() || val.is_omitted() {
            return false;
        }
        if let Some(b) = val.as_boolean() {
            return b;
        }
        if let Some(i) = val.as_int() {
            return i != 0;
        }
        if let Some(f) = val.as_float() {
            return f != 0.0;
        }
        let Some(layout) = (unsafe { value_layout(val) }) else {
            return true;
        };
        match layout {
            ObjectLayout::Cell => {
                let cell = value_as_raw_ptr(val).cast::<CellObject>();
                val = unsafe { (*cell).value.get_relaxed() };
            }
            ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => {
                return unsafe { read_string_bytes(val) }.is_some_and(|b| !b.is_empty());
            }
            ObjectLayout::Array => {
                return unsafe { array_len(val) } != 0;
            }
            ObjectLayout::Map => {
                return unsafe { map_len(val) } != 0;
            }
            ObjectLayout::Bytes => {
                return unsafe { read_bytes_slice(val) }.is_some_and(|b| !b.is_empty());
            }
            ObjectLayout::BigInt => {
                let raw = value_as_raw_ptr(val);
                let obj = unsafe {
                    ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                #[allow(clippy::cast_possible_truncation)]
                let count = unsafe { *obj.as_ref().limb_count() } as usize;
                let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
                return limbs.iter().any(|&limb| limb != 0);
            }
            _ => return true,
        }
    }
    true
}

/// Leaf non-allocating runtime truthiness check (`UnaryOp::Truthy` / `UnaryOp::Not`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_is_truthy(val_hdr: usize, val_pay: usize) -> u8 {
    u8::from(unsafe { is_truthy(value_from_parts(val_hdr, val_pay)) })
}

/// Runtime type test (`x is T`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_is_type(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
) -> bool {
    unsafe { is_type(&mut *worker, value_from_parts(val_hdr, val_pay), ty) }
}

/// C-ABI export resolving a virtual call's `TrampolineFn` pointer and unified
/// leading `frame_type_args` without invoking it, so compiled code invokes the
/// trampoline directly with zero Rust frames on `BexTaskStack` across suspension/migration.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn baml_rt_virtual_resolve(
    worker: *mut OSWorker,
    recv_hdr: usize,
    recv_pay: usize,
    iface: Option<ThinPtr<InterfaceObject>>,
    iface_type_args: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    out_type_args: *mut Value,
    type_arg_cap: usize,
    out_n_frame: *mut usize,
) -> *const c_void {
    unsafe {
        resolve_virtual_trampoline(
            &mut *worker,
            value_from_parts(recv_hdr, recv_pay),
            iface,
            iface_type_args,
            n_iface_args,
            method_idx,
            out_type_args,
            type_arg_cap,
            out_n_frame,
        )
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
            value_from_parts(recv_hdr, recv_pay),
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
            value_from_parts(recv_hdr, recv_pay),
            iface,
            field_idx,
            value_from_parts(val_hdr, val_pay),
        );
    }
}

// ============================================================================
// Exceptions & Panic
// ============================================================================

/// Sets the pending exception on `worker`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_throw(worker: *mut OSWorker, val_hdr: usize, val_pay: usize) {
    unsafe { (*worker).set_exception(value_from_parts(val_hdr, val_pay)) };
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
            value_from_parts(val_hdr, val_pay),
            value_from_parts(ctx_hdr, ctx_pay),
        );
    }
}

/// Raises a runtime panic message with `ValueHeaderFlags::IS_PANIC` set so
/// `catch (e) { baml.errors.Panic => ... }` and wildcard panic-skipping recognize it.
fn throw_panic_message(w: &mut OSWorker, msg: &str) {
    let val = w.alloc_string_val(msg).with_panic();
    w.set_exception(val);
}

/// Raises a typed `baml.panics.MapKeyNotFound { key }` panic when materialized,
/// falling back to a plain panic string otherwise.
fn throw_map_key_not_found(w: &mut OSWorker, key_str: &str) {
    let cls_opt = crate::reflect::type_context::RuntimeTypeContext::from_worker(w)
        .program()
        .and_then(|prog| {
            prog.classes().iter().copied().find(|&c| {
                let cref = unsafe { c.as_ref() };
                &**cref.name() == "MapKeyNotFound"
                    && cref
                        .package()
                        .is_some_and(|p| unsafe { &*p.as_ref().claimed_name == "baml" })
                    && cref.namespace_path().as_deref() == Some("panics")
            })
        });
    if let Some(cls) = cls_opt {
        let mark = w.root_mark();
        let k_val = w.alloc_string_val(key_str);
        let r_k = w.push_root(k_val);
        let k = w.get_root(r_k);
        let inst = crate::reflect::alloc_instance_with_fields(w, cls, &[], &[k]);
        w.pop_roots_to(mark);
        w.set_exception(inst.with_panic());
    } else {
        throw_panic_message(w, &format!("MapKeyNotFound: key `{key_str}` not found"));
    }
}

/// Raises a runtime panic message with formatted context on `worker`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_panic(worker: *mut OSWorker, msg_ptr: *const u8, msg_len: usize) {
    let w = unsafe { &mut *worker };
    let msg = unsafe { raw_str(msg_ptr, msg_len) };
    let formatted = format!("panic: {msg}");
    let val = w.alloc_string_val(&formatted).with_panic();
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
    let ctx = w.alloc_string_val(&ctx_str);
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
// Core Logging Native (`IntrinsicOp::Log`)
// ============================================================================

/// Writes a formatted BAML [`Value`] followed by a newline to stderr.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_eprintln(worker: *mut OSWorker, val_hdr: usize, val_pay: usize) {
    let w = unsafe { &mut *worker };
    if let Some(s) = unsafe { format_value_to_string(w, value_from_parts(val_hdr, val_pay)) } {
        w.in_native(|| {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(s.as_bytes());
            let _ = err.write_all(b"\n");
        });
    }
}

// ============================================================================
// BigInt Arithmetic & Conversion Natives (Two's-Complement `BigIntObject`)
// ============================================================================

/// Reads a `BIGINT` (or `INT`) [`Value`] into a `num_bigint::BigInt`.
pub unsafe fn bigint_to_num(val: Value) -> BigInt {
    if let Some(i) = val.as_int() {
        return BigInt::from(i);
    }
    if unsafe { value_layout(val) } == Some(ObjectLayout::BigInt) {
        let raw = value_as_raw_ptr(val);
        let obj = unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
        #[allow(clippy::cast_possible_truncation)]
        let count = unsafe { *obj.as_ref().limb_count() } as usize;
        if count == 0 {
            return BigInt::from(0);
        }
        let limbs = unsafe { bigint_limbs_ptr(raw) };
        let bytes = unsafe { std::slice::from_raw_parts(limbs.cast::<u8>(), count * 8) };
        BigInt::from_signed_bytes_le(bytes)
    } else {
        BigInt::from(0)
    }
}

/// Allocates a canonical two's-complement [`BigIntObject`] from a `num_bigint::BigInt`.
pub fn alloc_num_bigint(w: &mut OSWorker, v: &BigInt) -> Value {
    let bytes = v.to_signed_bytes_le();
    if bytes.is_empty() {
        return w.alloc_bigint_val(&[0]);
    }
    let sign_ext: u8 = if (bytes[bytes.len() - 1] & 0x80) != 0 {
        0xff
    } else {
        0x00
    };
    let limb_count = bytes.len().div_ceil(8);
    let mut limbs = Vec::with_capacity(limb_count);
    for chunk in bytes.chunks(8) {
        let mut buf = [sign_ext; 8];
        buf[..chunk.len()].copy_from_slice(chunk);
        limbs.push(u64::from_le_bytes(buf));
    }
    w.alloc_bigint_val(&limbs)
}

/// Compares two `BIGINT` values for exact equality.
unsafe fn bigint_eq(a: Value, b: Value) -> bool {
    let pa = value_as_raw_ptr(a);
    let pb = value_as_raw_ptr(b);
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
        let la = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(pa), ca) };
        let lb = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(pb), cb) };
        return la == lb;
    }
    unsafe { bigint_to_num(a) == bigint_to_num(b) }
}

/// Allocates a `BigIntObject` from a signed 64-bit integer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_from_i64(worker: *mut OSWorker, n: i64, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let val = w.alloc_bigint_i128_val(i128::from(n));
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `BigIntObject` from signed two's-complement little-endian bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_from_le_bytes(
    worker: *mut OSWorker,
    bytes_ptr: *const u8,
    bytes_len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let bytes = if bytes_ptr.is_null() || bytes_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(bytes_ptr, bytes_len) }
    };
    let val = alloc_num_bigint(w, &BigInt::from_signed_bytes_le(bytes));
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
    let a = unsafe { bigint_to_num(value_from_parts(lhs_hdr, lhs_pay)) };
    let b = unsafe { bigint_to_num(value_from_parts(rhs_hdr, rhs_pay)) };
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
    let a = unsafe { bigint_to_num(value_from_parts(lhs_hdr, lhs_pay)) };
    let b = unsafe { bigint_to_num(value_from_parts(rhs_hdr, rhs_pay)) };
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
    let v = -unsafe { bigint_to_num(value_from_parts(hdr, pay)) };
    let res = alloc_num_bigint(w, &v);
    if !out.is_null() {
        unsafe { *out = res };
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
    let res = w.alloc_bytes_val(data);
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
    let res = w.alloc_bytes_arc_val(arc);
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
    let a = value_from_parts(a_hdr, a_pay);
    let b = value_from_parts(b_hdr, b_pay);
    let sa = unsafe { read_bytes_slice(a).unwrap_or(&[]) };
    let sb = unsafe { read_bytes_slice(b).unwrap_or(&[]) };
    let mut buf = Vec::with_capacity(sa.len().saturating_add(sb.len()));
    buf.extend_from_slice(sa);
    buf.extend_from_slice(sb);
    let arc = ThinArc::<[u8]>::from(buf.as_slice());
    let res = w.alloc_bytes_arc_val(arc);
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
    let val = value_from_parts(hdr, pay);
    let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
    let lo = clamp_slice_index(start, bytes.len());
    let hi = clamp_slice_index(end, bytes.len());
    let slice = if lo < hi { &bytes[lo..hi] } else { &[] };
    let arc = ThinArc::<[u8]>::from(slice);
    let res = w.alloc_bytes_arc_val(arc);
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
    let val = value_from_parts(hdr, pay);
    // Copy into ThinArc<[u8]> BEFORE allocating the BytesObject shell so GC cannot move `val`.
    let arc = ThinArc::<[u8]>::from(unsafe { read_string_bytes(val).unwrap_or(&[]) });
    let res = w.alloc_bytes_arc_val(arc);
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
    let val = value_from_parts(hdr, pay);
    let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
    let Ok(valid_str) = std::str::from_utf8(bytes) else {
        w.throw_message("string.from_utf8: invalid UTF-8 sequence");
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let owned = valid_str.to_owned();
    let res = w.alloc_string_val(&owned);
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
    let val = value_from_parts(hdr, pay);
    let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
    let decoded = String::from_utf8_lossy(bytes).into_owned();
    let res = w.alloc_string_val(&decoded);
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
    if let Some(cls) = w.runtime().invalid_argument_class() {
        let mark = w.root_mark();
        let msg_val = w.alloc_string_val(msg);
        let r_msg = w.push_root(msg_val);
        let inst = unsafe { w.alloc_instance_val(cls) };
        let raw = value_as_raw_ptr(inst);
        let cls_ref = unsafe { cls.as_ref() };
        let base = usize::from(*cls_ref.type_args());
        if *cls_ref.field_count() > 0 {
            let slots = unsafe { instance_slots_ptr(raw) };
            w.heap()
                .store_slot(w.no_gc(), unsafe { &*slots.add(base) }, w.get_root(r_msg));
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

/// Allocates a new array of `len` elements, each holding `value`.
/// Zero or negative `len` returns an empty array.
pub unsafe fn array_filled(w: &mut OSWorker, len: i64, value: Value) -> Value {
    let Ok(n) = usize::try_from(len) else {
        return w.alloc_array_val(0, None);
    };
    if n == 0 {
        return w.alloc_array_val(0, None);
    }
    let mark = w.root_mark();
    let r_val = w.push_root(value);
    let arr_val = w.alloc_array_val(n, None);
    let cur_val = w.get_root(r_val);
    let arr_obj = value_as_raw_ptr(arr_val).cast::<ArrayObject>();
    let st_ptr = unsafe { (*arr_obj).ptr };
    let dst = unsafe { array_storage_data_ptr(st_ptr.addr().as_ptr().cast::<u8>()) };
    let no_gc = w.no_gc();
    for i in 0..n {
        w.heap().store_slot(no_gc, unsafe { &*dst.add(i) }, cur_val);
    }
    unsafe { publish_array_len_and_storage(w, arr_obj, n, st_ptr) };
    w.pop_roots_to(mark);
    arr_val
}

/// Lock-serialized removal of the element at `index` (negative counts from end),
/// shifting later elements left by 1. Returns `Value::NULL` if out of bounds.
pub unsafe fn array_remove_at(w: &mut OSWorker, arr: Value, index: i64) -> Value {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return Value::NULL;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let st = unsafe { (*obj).ptr };
    let Some(idx) = resolve_array_index(len, index) else {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Value::NULL;
    };

    let no_gc = w.no_gc();
    let removed = unsafe {
        let data = array_storage_data_ptr(st.addr().as_ptr().cast::<u8>());
        let elem = (*data.add(idx)).get_relaxed();
        let new_len = len - 1;
        for i in idx..new_len {
            w.heap()
                .store_slot(no_gc, &*data.add(i), (*data.add(i + 1)).get_relaxed());
        }
        publish_array_len_and_storage(w, obj, new_len, st);
        unlock_container(obj);
        elem
    };
    w.pop_roots_to(mark);
    removed
}

/// Lock-serialized insertion of `item` at `index` in `[-len, len]`, returning
/// the new length. Throws `baml.errors.InvalidArgument` if `index` is out of range.
pub unsafe fn array_insert(w: &mut OSWorker, arr: Value, item: Value, index: i64) -> i64 {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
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
        let st = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *st.as_ref().capacity() } as usize;

        let Some(pos) = resolve_insert_index(len, index) else {
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            throw_invalid_argument(
                w,
                &format!("Array.insert: index {index} out of range for length {len}"),
            );
            return 0;
        };

        if len < cap {
            let v = w.get_root(r_item);
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            let no_gc = w.no_gc();
            unsafe {
                for i in (pos..len).rev() {
                    w.heap()
                        .store_slot(no_gc, &*data.add(i + 1), (*data.add(i)).get_relaxed());
                }
                w.heap().store_slot(no_gc, &*data.add(pos), v);
                publish_array_len_and_storage(w, obj, len + 1, st);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            #[allow(clippy::cast_possible_wrap)]
            return (len + 1) as i64;
        }

        let desired_cap = if cap == 0 { 4 } else { cap.saturating_mul(2) };
        unsafe { unlock_container(obj) };

        let new_storage = w.alloc_array_storage(desired_cap);
        let r_new_storage =
            w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_storage.cast::<Object>()) });

        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let cur_len = unsafe { (*obj).len as usize };
        let cur_st = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cur_cap = unsafe { *cur_st.as_ref().capacity() } as usize;

        let Some(cur_pos) = resolve_insert_index(cur_len, index) else {
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            throw_invalid_argument(
                w,
                &format!("Array.insert: index {index} out of range for length {cur_len}"),
            );
            return 0;
        };

        if cur_len < cur_cap {
            let v = w.get_root(r_item);
            let data = unsafe { array_storage_data_ptr(cur_st.addr().as_ptr().cast::<u8>()) };
            let no_gc = w.no_gc();
            unsafe {
                for i in (cur_pos..cur_len).rev() {
                    w.heap()
                        .store_slot(no_gc, &*data.add(i + 1), (*data.add(i)).get_relaxed());
                }
                w.heap().store_slot(no_gc, &*data.add(cur_pos), v);
                publish_array_len_and_storage(w, obj, cur_len + 1, cur_st);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            #[allow(clippy::cast_possible_wrap)]
            return (cur_len + 1) as i64;
        }

        if cur_len < desired_cap {
            let prealloc_raw = value_as_raw_ptr(w.get_root(r_new_storage));
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            let v = w.get_root(r_item);
            let no_gc = w.no_gc();
            unsafe {
                let dst = array_storage_data_ptr(prealloc_raw);
                if cur_len > 0 {
                    let src = array_storage_data_ptr(cur_st.addr().as_ptr().cast::<u8>());
                    for i in 0..cur_pos {
                        w.heap()
                            .store_slot(no_gc, &*dst.add(i), (*src.add(i)).get_relaxed());
                    }
                    for i in cur_pos..cur_len {
                        w.heap()
                            .store_slot(no_gc, &*dst.add(i + 1), (*src.add(i)).get_relaxed());
                    }
                }
                w.heap().store_slot(no_gc, &*dst.add(cur_pos), v);
                publish_array_len_and_storage(w, obj, cur_len + 1, prealloc);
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
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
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
    if unsafe { value_layout(replace) } == Some(ObjectLayout::Array) {
        let rep_obj = value_as_raw_ptr(replace).cast::<ArrayObject>();
        let (rep_len, rep_st) = unsafe { snapshot_array_len_and_storage(rep_obj) };
        if rep_len > 0 {
            rep_roots.reserve(rep_len);
            let rep_data = unsafe { array_storage_data_ptr(rep_st.addr().as_ptr().cast::<u8>()) };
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
        let st = unsafe { (*obj).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *st.as_ref().capacity() } as usize;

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
                    publish_array_len_and_storage(w, obj, 0, st);
                    unlock_container(obj);
                }
                w.pop_roots_to(mark);
                return;
            }
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            let tail_start = pos + del_count;
            let tail_len = len - tail_start;
            let new_tail_start = pos + rep_len;
            let no_gc = w.no_gc();
            unsafe {
                if new_tail_start > tail_start {
                    for k in (0..tail_len).rev() {
                        w.heap().store_slot(
                            no_gc,
                            &*data.add(new_tail_start + k),
                            (*data.add(tail_start + k)).get_relaxed(),
                        );
                    }
                } else if new_tail_start < tail_start {
                    for k in 0..tail_len {
                        w.heap().store_slot(
                            no_gc,
                            &*data.add(new_tail_start + k),
                            (*data.add(tail_start + k)).get_relaxed(),
                        );
                    }
                }
                for (j, &r_elem) in rep_roots.iter().enumerate() {
                    w.heap()
                        .store_slot(no_gc, &*data.add(pos + j), w.get_root(r_elem));
                }
                publish_array_len_and_storage(w, obj, new_len, st);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        let desired_cap = new_len.max(cap.saturating_mul(2)).max(4);
        unsafe { unlock_container(obj) };

        let new_storage = w.alloc_array_storage(desired_cap);
        let r_new_storage =
            w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_storage.cast::<Object>()) });

        let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
        #[allow(clippy::cast_possible_truncation)]
        let cur_len = unsafe { (*obj).len as usize };
        let cur_st = unsafe { (*obj).ptr };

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
            let prealloc_raw = value_as_raw_ptr(w.get_root(r_new_storage));
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            let no_gc = w.no_gc();
            unsafe {
                let dst = array_storage_data_ptr(prealloc_raw);
                if cur_len > 0 {
                    let src = array_storage_data_ptr(cur_st.addr().as_ptr().cast::<u8>());
                    for i in 0..cur_pos {
                        w.heap()
                            .store_slot(no_gc, &*dst.add(i), (*src.add(i)).get_relaxed());
                    }
                    let tail_start = cur_pos + cur_del;
                    let new_tail_start = cur_pos + rep_len;
                    for k in 0..(cur_len - tail_start) {
                        w.heap().store_slot(
                            no_gc,
                            &*dst.add(new_tail_start + k),
                            (*src.add(tail_start + k)).get_relaxed(),
                        );
                    }
                }
                for (j, &r_elem) in rep_roots.iter().enumerate() {
                    w.heap()
                        .store_slot(no_gc, &*dst.add(cur_pos + j), w.get_root(r_elem));
                }
                publish_array_len_and_storage(w, obj, cur_new_len, prealloc);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return;
        }

        unsafe { unlock_container(obj) };
        w.pop_roots_to(r_new_storage);
    }
}

/// Lock-serialized clear of a `MapObject` (`len = 0, used = 0, entries = empty_map_entries, index = None`).
pub unsafe fn map_clear(w: &mut OSWorker, map: Value) {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return;
    }
    let empty_entries = w.sentinels().empty_map_entries;
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    unsafe {
        publish_map_backing(w, obj, empty_entries, None);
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
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return w.alloc_array_val(0, None);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let flat_len = len
            .checked_mul(2)
            .expect("map entries array length overflow");

        let out = w.alloc_array_val(flat_len, None);
        let r_out = w.push_root(out);

        let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_len = unsafe { (*cur_map).len } as usize;
        let cur_flat = cur_len
            .checked_mul(2)
            .expect("map entries array length overflow");
        let dst_arr = value_as_raw_ptr(w.get_root(r_out)).cast::<ArrayObject>();
        let dst_st = unsafe { (*dst_arr).ptr };
        #[allow(clippy::cast_possible_truncation)]
        let dst_cap = unsafe { *dst_st.as_ref().capacity() } as usize;

        if cur_flat > dst_cap {
            unsafe { unlock_container(cur_map) };
            w.pop_roots_to(r_out);
            continue;
        }

        unsafe {
            let entries_ptr = (*cur_map).entries;
            #[allow(clippy::cast_possible_truncation)]
            let cap = *entries_ptr.as_ref().capacity() as usize;
            if cur_len > 0 && cap > 0 {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                let limit = ((*cur_map).used as usize).min(cap);
                let records = map_entries_records_ptr(entries_raw);
                let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
                let dst = array_storage_data_ptr(dst_st.addr().as_ptr().cast::<u8>());
                let no_gc = w.no_gc();
                let mut written = 0usize;
                for i in 0..limit {
                    if written + 2 > dst_cap {
                        break;
                    }
                    if *hashes.add(i) != 0 {
                        let rec = &*records.add(i);
                        w.heap()
                            .store_slot(no_gc, &*dst.add(written), rec.key.get_relaxed());
                        w.heap()
                            .store_slot(no_gc, &*dst.add(written + 1), rec.value.get_relaxed());
                        written += 2;
                    }
                }
                publish_array_len_and_storage(w, dst_arr, written, dst_st);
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
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) || index < 0 {
        return Value::NULL;
    }
    let Ok(target) = usize::try_from(index) else {
        return Value::NULL;
    };
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    let found = unsafe {
        let entries_ptr = (*obj).entries;
        #[allow(clippy::cast_possible_truncation)]
        let cap = *entries_ptr.as_ref().capacity() as usize;
        if cap > 0 {
            let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
            let limit = ((*obj).used as usize).min(cap);
            let records = map_entries_records_ptr(entries_raw);
            let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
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
        w.alloc_tuple_val(&pair)
    } else {
        Value::NULL
    };
    w.pop_roots_to(mark);
    res
}

/// Returns the existing value for `key` if present, or atomically inserts
/// `(key, default)` at the end and returns `default`.
pub unsafe fn map_get_or_insert(w: &mut OSWorker, map: Value, key: Value, default: Value) -> Value {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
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
    if w.has_exception() {
        w.pop_roots_to(mark);
        return Value::NULL;
    }

    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let entries_ptr = unsafe { (*obj).entries };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;

        if cap == 0 {
            unsafe { unlock_container(obj) };
            let init_cap = 4usize;
            let new_entries = w.alloc_map_entries(init_cap);
            let r_entries = w
                .push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_entries.cast::<Object>()) });

            let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
            if unsafe { *(*obj).entries.as_ref().capacity() } == 0 {
                let ne_raw = value_as_raw_ptr(w.get_root(r_entries));
                let ne = unsafe {
                    ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(ne_raw.cast()))
                };
                unsafe {
                    map_install_rehashed_locked(w, obj, ne, None, init_cap);
                    unlock_map_bump_version(obj);
                }
            } else {
                unsafe { unlock_container(obj) };
            }
            w.pop_roots_to(r_entries);
            continue;
        }

        let Ok((obj, probe_res)) =
            (unsafe { map_probe_or_custom_eq_locked(w, r_map, r_key, hash, obj) })
        else {
            if w.has_exception() {
                w.pop_roots_to(mark);
                return Value::NULL;
            }
            continue;
        };
        let entries_ptr = unsafe { (*obj).entries };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
        let cur_key = w.get_root(r_key);
        match probe_res {
            Ok((existing_idx, _bucket)) => {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                let existing = unsafe {
                    let rec = &*map_entries_records_ptr(entries_raw).add(existing_idx);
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
                    let r_entries = w.push_root(unsafe {
                        Value::object(TAG_OBJ_GENERIC, new_entries.cast::<Object>())
                    });
                    let r_index = if next_cap > SMALL_MAP_MAX_CAP {
                        let new_index = w.alloc_map_index((next_cap * 2).next_power_of_two());
                        Some(w.push_root(unsafe {
                            Value::object(TAG_OBJ_GENERIC, new_index.cast::<Object>())
                        }))
                    } else {
                        None
                    };

                    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
                    let cur_used = unsafe { (*obj).used } as usize;
                    let cur_live = unsafe { (*obj).len } as usize;
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { *(*obj).entries.as_ref().capacity() } as usize;
                    #[allow(clippy::cast_possible_truncation)]
                    let still_needs_rehash = match unsafe { (*obj).index } {
                        Some(idx_ptr) => {
                            let sc = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
                            cur_used >= cur_cap || (cur_used + 1) * 10 > sc * 7
                        }
                        None => cur_used >= cur_cap,
                    };

                    if still_needs_rehash && cur_live < next_cap {
                        let ne_raw = value_as_raw_ptr(w.get_root(r_entries));
                        let ne = unsafe {
                            ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                                ne_raw.cast(),
                            ))
                        };
                        let ni = r_index.map(|ri| {
                            let ni_raw = value_as_raw_ptr(w.get_root(ri));
                            unsafe {
                                ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(
                                    ni_raw.cast(),
                                ))
                            }
                        });
                        unsafe {
                            map_install_rehashed_locked(w, obj, ne, ni, next_cap);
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
                let no_gc = w.no_gc();
                unsafe {
                    let rec = &*map_entries_records_ptr(entries_raw).add(used);
                    let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
                    w.heap().store_slot(no_gc, &rec.key, cur_key);
                    w.heap().store_slot(no_gc, &rec.value, cur_val);
                    (&*hashes.add(used).cast::<AtomicU32>()).store(hash, Ordering::Release);
                    if let (Some(idx_ptr), Some(bucket)) = (index_opt, bucket_opt) {
                        fence(Ordering::Release);
                        let slots = map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>());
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
    if unsafe { value_layout(bytes_val) } != Some(ObjectLayout::Bytes) {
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
    let pay = value_raw_payload(val);
    for &(r_src, r_dst) in visited {
        let src = w.get_root(r_src);
        if value_raw_payload(src) == pay && src.is_object() {
            return Some(w.get_root(r_dst));
        }
    }
    None
}

unsafe fn deep_copy_rec(w: &mut OSWorker, val: Value, visited: &mut Vec<(usize, usize)>) -> Value {
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Array) => {
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let obj = value_as_raw_ptr(val).cast::<ArrayObject>();
            let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
            let elem_ty = Some(unsafe { (*obj).ty });

            let dst = w.alloc_array_val(len, elem_ty);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            let mut i = 0usize;
            loop {
                let cur_src = value_as_raw_ptr(w.get_root(r_src)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_src) };
                if i >= cur_len {
                    break;
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                let cloned_elem = unsafe { deep_copy_rec(w, elem, visited) };
                let cur_dst = w.get_root(r_dst);
                unsafe { array_push(w, cur_dst, cloned_elem) };
                i += 1;
            }
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Map) => {
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let obj = value_as_raw_ptr(val).cast::<MapObject>();
            let len =
                unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            let key_ty = Some(unsafe { (*obj).key_ty });
            let val_ty = Some(unsafe { (*obj).value_ty });

            let dst = w.alloc_map_val(len, key_ty, val_ty);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            // Snapshot live `(key, value)` pairs under lock before recursing.
            let mut raw_pairs: Vec<(Value, Value)> = Vec::with_capacity(len);
            let cur_map = unsafe { lock_container_rooted::<MapObject>(w, r_src) };
            unsafe {
                let entries_ptr = (*cur_map).entries;
                #[allow(clippy::cast_possible_truncation)]
                let cap = *entries_ptr.as_ref().capacity() as usize;
                if cap > 0 {
                    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                    let limit = ((*cur_map).used as usize).min(cap);
                    let records = map_entries_records_ptr(entries_raw);
                    let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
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
        Some(ObjectLayout::Instance) => {
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls.as_ref() };
            let type_args = usize::from(*cls_ref.type_args());
            let field_count = usize::from(*cls_ref.field_count());

            let dst = unsafe { w.alloc_instance_val(cls) };
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            // Copy generic type_arg slots verbatim.
            let src_raw = value_as_raw_ptr(w.get_root(r_src));
            let dst_raw = value_as_raw_ptr(w.get_root(r_dst));
            let src_slots = unsafe { instance_slots_ptr(src_raw) };
            let dst_slots = unsafe { instance_slots_ptr(dst_raw) };
            let no_gc = w.no_gc();
            for i in 0..type_args {
                unsafe {
                    w.heap().store_slot(
                        no_gc,
                        &*dst_slots.add(i),
                        (*src_slots.add(i)).get_relaxed(),
                    );
                }
            }

            // Deep-copy field slots (reloading relocated pointers on every step).
            for i in 0..field_count {
                let cur_src_raw = value_as_raw_ptr(w.get_root(r_src));
                let field_val =
                    unsafe { (*instance_slots_ptr(cur_src_raw).add(type_args + i)).get_relaxed() };
                let cloned_field = unsafe { deep_copy_rec(w, field_val, visited) };
                let cur_dst_raw = value_as_raw_ptr(w.get_root(r_dst));
                w.heap().store_slot(
                    w.no_gc(),
                    unsafe { &*instance_slots_ptr(cur_dst_raw).add(type_args + i) },
                    cloned_field,
                );
            }
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Tuple) => {
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;

            let placeholders = vec![Value::NULL; len];
            let dst = w.alloc_tuple_val(&placeholders);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));

            for i in 0..len {
                let cur_src_raw = value_as_raw_ptr(w.get_root(r_src));
                let src_slot = unsafe { tuple_data_ptr(cur_src_raw).add(i) };
                let slot_ty = unsafe { (*src_slot).ty };
                let elem = unsafe { (*src_slot).value };
                let cloned_elem = unsafe { deep_copy_rec(w, elem, visited) };
                let cur_dst_raw = value_as_raw_ptr(w.get_root(r_dst));
                let dst_slot = unsafe { tuple_data_ptr(cur_dst_raw).add(i) };
                unsafe {
                    (*dst_slot).ty = slot_ty;
                    (*dst_slot).value = cloned_elem;
                }
            }
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Bytes) => {
            if let Some(existing) = deep_copy_find_visited(w, visited, val) {
                return existing;
            }
            let r_src = w.push_root(val);
            let owned = unsafe { read_bytes_slice(val).unwrap_or(&[]) }.to_vec();
            let dst = w.alloc_bytes_val(&owned);
            let r_dst = w.push_root(dst);
            visited.push((r_src, r_dst));
            w.get_root(r_dst)
        }
        // Primitives, immutable strings/bigints/enums/types, closures, futures, and
        // native `rust class` handles are shared directly.
        _ => val,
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
    let res = unsafe { array_filled(&mut *worker, len, value_from_parts(val_hdr, val_pay)) };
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
    let res = unsafe { array_remove_at(&mut *worker, value_from_parts(arr_hdr, arr_pay), index) };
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
            value_from_parts(arr_hdr, arr_pay),
            value_from_parts(item_hdr, item_pay),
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
            value_from_parts(arr_hdr, arr_pay),
            start,
            count,
            value_from_parts(replace_hdr, replace_pay),
        );
    }
}

/// Clears all entries from a `MapObject` (`len = 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_clear(worker: *mut OSWorker, map_hdr: usize, map_pay: usize) {
    unsafe { map_clear(&mut *worker, value_from_parts(map_hdr, map_pay)) };
}

/// Writes a flat `[key0, val0, key1, val1, ...]` array snapshot of `map` to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_entries(
    worker: *mut OSWorker,
    map_hdr: usize,
    map_pay: usize,
    out: *mut Value,
) {
    let res = unsafe { map_entries(&mut *worker, value_from_parts(map_hdr, map_pay)) };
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
    let res = unsafe { map_entry_at(&mut *worker, value_from_parts(map_hdr, map_pay), index) };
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
            value_from_parts(map_hdr, map_pay),
            value_from_parts(key_hdr, key_pay),
            value_from_parts(default_hdr, default_pay),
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
    unsafe { bytes_sort(&mut *worker, value_from_parts(bytes_hdr, bytes_pay)) };
}

/// Deep-copies `val` (preserving sharing and cycles) into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_deep_copy(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    out: *mut Value,
) {
    let res = unsafe { deep_copy(&mut *worker, value_from_parts(val_hdr, val_pay)) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Returns `1` iff `arr` is empty or its first element is a primitive sortable
/// domain (`int`, `float`, `bool`, `bigint`, or `string`), `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_is_primitive(arr_hdr: usize, arr_pay: usize) -> u64 {
    let val = value_from_parts(arr_hdr, arr_pay);
    if unsafe { value_layout(val) } != Some(ObjectLayout::Array) {
        return 0;
    }
    let obj = value_as_raw_ptr(val).cast::<ArrayObject>();
    let (len, st) = unsafe { snapshot_array_len_and_storage(obj) };
    if len == 0 {
        return 1;
    }
    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
    let elem = unsafe { (*data).get_relaxed() };
    let is_prim = elem.as_int().is_some()
        || elem.as_float().is_some()
        || elem.as_boolean().is_some()
        || matches!(
            unsafe { value_layout(elem) },
            Some(
                ObjectLayout::String
                    | ObjectLayout::SmolString
                    | ObjectLayout::StringSlice
                    | ObjectLayout::BigInt
            )
        );
    u64::from(is_prim)
}

// ============================================================================
// Remaining Core HeapOps:
//   - PreserveErrorContext (`baml.errors.UnknownError._preserve_context`)
//   - ArrayPrimitiveSort (`baml._rust_sort`)
//   - CompareStructuralDefault (`baml._compare_structural_default`)
//   - HashStructuralDefault (`baml._hash_structural_default`)
//   - DispatchBinaryOp (`baml.ops.__dispatch_binary`)
// ============================================================================

/// Preserves/transfers any active exception context from `src` to `dst`
/// (`baml.errors.UnknownError._preserve_context`).
///
/// Non-allocating and GC-safe: if `worker` currently holds a pending exception
/// matching `src`, re-associates it with `dst`; otherwise a safe no-op.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_preserve_error_context(
    worker: *mut OSWorker,
    src_hdr: usize,
    src_pay: usize,
    dst_hdr: usize,
    dst_pay: usize,
) {
    if worker.is_null() {
        return;
    }
    let src = value_from_parts(src_hdr, src_pay);
    let dst = value_from_parts(dst_hdr, dst_pay);
    if src.to_words() == dst.to_words() {
        return;
    }
    let w = unsafe { &mut *worker };
    if w.ext.has_exception != 0 && w.ext.thrown_value.to_words() == src.to_words() {
        w.ext.thrown_value = dst;
    }
}

/// BAML's total float order: `-inf < ... < -0.0 == 0.0 < ... < +inf < NaN`, `NaN == NaN`.
#[inline]
fn cmp_float_total(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b)
        .unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

#[inline]
#[allow(clippy::cast_precision_loss)]
fn primitive_val_as_f64(v: Value) -> f64 {
    if let Some(i) = v.as_int() {
        i as f64
    } else {
        v.as_float().unwrap_or(0.0)
    }
}

#[derive(Clone, Copy)]
enum PrimitiveSortDomain {
    Int,
    Float,
    Bool,
    String,
    BigInt,
}

/// In-place stable natural-order sort for homogeneous primitive arrays
/// (`int`, `float`, `bool`, `string`, `bigint`) returning `arr` in `out`.
///
/// Zero GC allocations happen while holding the array lock.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_primitive_sort(
    worker: *mut OSWorker,
    arr_hdr: usize,
    arr_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let arr = value_from_parts(arr_hdr, arr_pay);
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        throw_panic_message(w, "InvalidArgument: array_primitive_sort expected an array");
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    }

    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len } as usize;
    let st = unsafe { (*obj).ptr };

    if len <= 1 {
        unsafe { unlock_container(obj) };
        let res = w.get_root(r_arr);
        w.pop_roots_to(mark);
        if !out.is_null() {
            unsafe { *out = res };
        }
        return;
    }

    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };

    let mut elems: Vec<Value> = Vec::with_capacity(len);
    let mut has_int = false;
    let mut has_float = false;
    let mut has_bool = false;
    let mut has_bigint = false;
    let mut has_string = false;
    let mut err_msg: Option<&'static str> = None;

    for i in 0..len {
        let elem = unsafe { (*data.add(i)).get_relaxed() };
        if elem.as_int().is_some() {
            has_int = true;
        } else if elem.as_float().is_some() {
            has_float = true;
        } else if elem.as_boolean().is_some() {
            has_bool = true;
        } else if elem.is_null() {
            err_msg = Some("InvalidArgument: natural ordering does not support null");
            break;
        } else {
            match unsafe { value_layout(elem) } {
                Some(ObjectLayout::BigInt) => has_bigint = true,
                Some(
                    ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice,
                ) => has_string = true,
                _ => {
                    err_msg = Some(
                        "InvalidArgument: natural ordering does not support non-primitive values",
                    );
                    break;
                }
            }
        }
        elems.push(elem);
    }

    let domain = if err_msg.is_some() {
        None
    } else if has_bool && (has_int || has_float || has_bigint || has_string) {
        err_msg = Some(
            "InvalidArgument: natural ordering does not support mixing bool with other values",
        );
        None
    } else if has_string && (has_int || has_float || has_bigint) {
        err_msg = Some(
            "InvalidArgument: natural ordering does not support mixing string with numeric values",
        );
        None
    } else if has_float && has_bigint {
        err_msg = Some(
            "InvalidArgument: natural ordering does not support mixing float and bigint values",
        );
        None
    } else if has_bool {
        Some(PrimitiveSortDomain::Bool)
    } else if has_string {
        Some(PrimitiveSortDomain::String)
    } else if has_float {
        Some(PrimitiveSortDomain::Float)
    } else if has_bigint {
        Some(PrimitiveSortDomain::BigInt)
    } else {
        Some(PrimitiveSortDomain::Int)
    };

    let Some(domain) = domain else {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        throw_panic_message(
            w,
            err_msg.unwrap_or("InvalidArgument: invalid array for primitive sort"),
        );
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };

    let no_gc = w.no_gc();
    match domain {
        PrimitiveSortDomain::Int => {
            elems.sort_by_key(|a| a.as_int().unwrap_or(0));
            for (i, v) in elems.into_iter().enumerate() {
                w.heap().store_slot(no_gc, unsafe { &*data.add(i) }, v);
            }
        }
        PrimitiveSortDomain::Float => {
            elems.sort_by(|a, b| {
                cmp_float_total(primitive_val_as_f64(*a), primitive_val_as_f64(*b))
            });
            for (i, v) in elems.into_iter().enumerate() {
                w.heap().store_slot(no_gc, unsafe { &*data.add(i) }, v);
            }
        }
        PrimitiveSortDomain::Bool => {
            elems.sort_by_key(|a| a.as_boolean().unwrap_or(false));
            for (i, v) in elems.into_iter().enumerate() {
                w.heap().store_slot(no_gc, unsafe { &*data.add(i) }, v);
            }
        }
        PrimitiveSortDomain::String => {
            elems.sort_by(|a, b| {
                let sa = unsafe { read_str(*a) }.unwrap_or("");
                let sb = unsafe { read_str(*b) }.unwrap_or("");
                sa.cmp(sb)
            });
            for (i, v) in elems.into_iter().enumerate() {
                w.heap().store_slot(no_gc, unsafe { &*data.add(i) }, v);
            }
        }
        PrimitiveSortDomain::BigInt => {
            let mut keyed: Vec<(Value, BigInt)> = elems
                .into_iter()
                .map(|v| {
                    let bi = if let Some(i) = v.as_int() {
                        BigInt::from(i)
                    } else {
                        unsafe { bigint_to_num(v) }
                    };
                    (v, bi)
                })
                .collect();
            keyed.sort_by(|(_, a), (_, b)| a.cmp(b));
            for (i, (v, _)) in keyed.into_iter().enumerate() {
                w.heap().store_slot(no_gc, unsafe { &*data.add(i) }, v);
            }
        }
    }

    unsafe { unlock_container(obj) };
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Dereferences any `CellObject` indirections on `val` (up to `MAX_RECURSION_DEPTH`).
fn unwrap_cells(mut v: Value) -> Option<Value> {
    let mut steps = 0usize;
    while unsafe { value_layout(v) } == Some(ObjectLayout::Cell) {
        let ptr = value_as_raw_ptr(v).cast::<CellObject>();
        if ptr.is_null() || steps >= MAX_RECURSION_DEPTH {
            return None;
        }
        v = unsafe { (*ptr).value.get_relaxed() };
        steps += 1;
    }
    Some(v)
}

/// Invokes a resolved `TrampolineFn` pointer with `args`, rooting every
/// non-`OMITTED` argument in place across GC.
unsafe fn invoke_trampoline_rooted(
    w: &mut OSWorker,
    fn_ptr: *const c_void,
    args: &[Value],
) -> Value {
    let mut full_args: Vec<Value> = args.to_vec();
    let ext_mark = w.external_root_mark();
    let args_len = full_args.len();
    let base = full_args.as_mut_ptr();
    for i in 0..args_len {
        let slot_ptr = unsafe { base.add(i) };
        if unsafe { !(*slot_ptr).is_omitted() } {
            unsafe { w.push_external_value_root(slot_ptr) };
        }
    }

    let mut out = Value::NULL;
    let trampoline: TrampolineFn = unsafe { std::mem::transmute(fn_ptr) };
    let w_ptr = ptr::from_mut(w).cast::<c_void>();
    unsafe {
        trampoline(
            w_ptr,
            base.cast_const(),
            args_len,
            &raw mut out,
            ptr::null(),
            0,
        );
    }

    w.pop_external_roots_to(ext_mark);
    drop(full_args);
    out
}

/// Resolves a **custom (non-default)** implementation of `iface` method `method_idx`
/// for `val`, returning `None` if no rule matches or the matched rule only points to
/// the interface's default / structural-default implementation.
unsafe fn resolve_custom_interface_method(
    w: &mut OSWorker,
    val: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    method_idx: usize,
) -> Option<*const c_void> {
    let iface_ptr = iface?;
    let rule_ptr = unsafe { resolve_interface_rule(w, val, iface_ptr) }?;
    let rule = unsafe { &*rule_ptr };
    let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
    let rule_fn = rule_methods
        .get(method_idx)
        .and_then(Option::as_ref)
        .map(|m| unsafe { m.function.as_ref().entry.as_ptr().as_ptr().cast_const() })?;

    let iface_ref = unsafe { iface_ptr.as_ref() };
    let default_fn = iface_ref
        .methods()
        .get(method_idx)
        .and_then(|m| m.default_fn)
        .map(|f| unsafe { f.as_ref().entry.as_ptr().as_ptr().cast_const() });

    if default_fn == Some(rule_fn) {
        None
    } else {
        Some(rule_fn.cast::<c_void>())
    }
}

fn ordering_from_baml_value(val: Value) -> Option<std::cmp::Ordering> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::EnumVariant) {
        return None;
    }
    let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
    match unsafe { &*(*ev).name } {
        "Less" => Some(std::cmp::Ordering::Less),
        "Equal" => Some(std::cmp::Ordering::Equal),
        "Greater" => Some(std::cmp::Ordering::Greater),
        _ => None,
    }
}

fn ordering_to_baml_value(
    w: &OSWorker,
    ordering_enum: Option<ThinPtr<EnumObject>>,
    ord: std::cmp::Ordering,
) -> Value {
    let Some(en) = ordering_enum.or_else(|| w.runtime().ordering_enum()) else {
        return Value::NULL;
    };
    let target_name = match ord {
        std::cmp::Ordering::Less => "Less",
        std::cmp::Ordering::Equal => "Equal",
        std::cmp::Ordering::Greater => "Greater",
    };
    let variants = unsafe { en.as_ref().variants() };
    for &vptr in variants {
        let ev = unsafe { vptr.as_ref() };
        if &*ev.name == target_name {
            return unsafe { enum_variant_to_value(vptr) };
        }
    }
    let fallback_idx = match ord {
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Equal => 1,
        std::cmp::Ordering::Greater => 2,
    };
    variants
        .get(fallback_idx)
        .map_or(Value::NULL, |&vptr| unsafe { enum_variant_to_value(vptr) })
}

#[inline]
unsafe fn value_kind_rank(val: Value) -> u8 {
    if val.is_null() {
        0
    } else if val.as_boolean().is_some() {
        1
    } else if val.as_int().is_some() {
        2
    } else if val.as_float().is_some() {
        3
    } else if val.is_omitted() {
        4
    } else if let Some(layout) = unsafe { value_layout(val) } {
        match layout {
            ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => 10,
            _ => 20u8.saturating_add(layout as u8),
        }
    } else {
        255
    }
}

unsafe fn compare_structural_depth(
    w: &mut OSWorker,
    compare_iface: Option<ThinPtr<InterfaceObject>>,
    lhs: Value,
    rhs: Value,
    active: &mut Vec<(usize, usize)>,
    allow_custom: bool,
    depth: usize,
) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering as StdOrdering;

    if depth >= MAX_RECURSION_DEPTH {
        return Some(StdOrdering::Equal);
    }
    let (Some(lhs), Some(rhs)) = (unwrap_cells(lhs), unwrap_cells(rhs)) else {
        return Some(StdOrdering::Equal);
    };
    if lhs.to_words() == rhs.to_words() {
        return Some(StdOrdering::Equal);
    }

    // Fast paths for built-in primitive types.
    if lhs.is_null() && rhs.is_null() {
        return Some(StdOrdering::Equal);
    }
    if let (Some(a), Some(b)) = (lhs.as_boolean(), rhs.as_boolean()) {
        return Some(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        return Some(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        return Some(cmp_float_total(a, b));
    }

    let ll = unsafe { value_layout(lhs) };
    let rl = unsafe { value_layout(rhs) };
    match (ll, rl) {
        (
            Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice),
            Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice),
        ) => {
            let sa = unsafe { read_str(lhs) }.unwrap_or("");
            let sb = unsafe { read_str(rhs) }.unwrap_or("");
            return Some(sa.cmp(sb));
        }
        (Some(ObjectLayout::BigInt), Some(ObjectLayout::BigInt)) => {
            let ba = unsafe { bigint_to_num(lhs) };
            let bb = unsafe { bigint_to_num(rhs) };
            return Some(ba.cmp(&bb));
        }
        (Some(ObjectLayout::Bytes), Some(ObjectLayout::Bytes)) => {
            let ba = unsafe { read_bytes_slice(lhs) }.unwrap_or(&[]);
            let bb = unsafe { read_bytes_slice(rhs) }.unwrap_or(&[]);
            return Some(ba.cmp(bb));
        }
        _ => {}
    }

    // Honor custom `baml.ops.Compare.cmp` overrides on nested values (or classes/enums).
    if allow_custom
        && let Some(fn_ptr) = unsafe { resolve_custom_interface_method(w, lhs, compare_iface, 0) }
    {
        let res = unsafe { invoke_trampoline_rooted(w, fn_ptr, &[lhs, rhs]) };
        if w.has_exception() {
            return None;
        }
        return match ordering_from_baml_value(res) {
            Some(ord) => Some(ord),
            None => {
                throw_panic_message(
                    w,
                    "TypeError: baml.ops.Compare.cmp did not return baml.ops.Ordering",
                );
                None
            }
        };
    }

    let kl = unsafe { value_kind_rank(lhs) };
    let kr = unsafe { value_kind_rank(rhs) };
    if kl != kr {
        return Some(kl.cmp(&kr));
    }

    match ll {
        Some(ObjectLayout::EnumVariant) => {
            let ea = value_as_raw_ptr(lhs).cast::<EnumVariantObject>();
            let eb = value_as_raw_ptr(rhs).cast::<EnumVariantObject>();
            if unsafe { (*ea).owner == (*eb).owner } {
                Some(unsafe { (*ea).index.cmp(&(*eb).index) })
            } else {
                Some(unsafe { (*ea).type_tag.raw().cmp(&(*eb).type_tag.raw()) })
            }
        }
        Some(ObjectLayout::Tuple) => {
            let pa = value_raw_payload(lhs);
            let pb = value_raw_payload(rhs);
            if pa == 0 || pb == 0 {
                return Some(StdOrdering::Equal);
            }
            if active.iter().any(|&(ra, rb)| {
                value_raw_payload(w.get_root(ra)) == pa && value_raw_payload(w.get_root(rb)) == pb
            }) {
                return Some(StdOrdering::Equal);
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            active.push((rl, rr));

            let mut i = 0usize;
            let result = loop {
                let cur_l = value_as_raw_ptr(w.get_root(rl));
                let cur_r = value_as_raw_ptr(w.get_root(rr));
                let ta = unsafe {
                    ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(cur_l.cast()))
                };
                let tb = unsafe {
                    ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(cur_r.cast()))
                };
                let len_a = unsafe { *ta.as_ref().len() } as usize;
                let len_b = unsafe { *tb.as_ref().len() } as usize;
                let common = len_a.min(len_b);
                if i >= common {
                    break Some(len_a.cmp(&len_b));
                }
                let ea = unsafe { (*tuple_data_ptr(cur_l).add(i)).value };
                let eb = unsafe { (*tuple_data_ptr(cur_r).add(i)).value };
                match unsafe {
                    compare_structural_depth(w, compare_iface, ea, eb, active, true, depth + 1)
                } {
                    Some(StdOrdering::Equal) => i += 1,
                    other => break other,
                }
            };

            active.pop();
            w.pop_roots_to(mark);
            result
        }
        Some(ObjectLayout::Array) => {
            let pa = value_raw_payload(lhs);
            let pb = value_raw_payload(rhs);
            if pa == 0 || pb == 0 {
                return Some(StdOrdering::Equal);
            }
            if active.iter().any(|&(ra, rb)| {
                value_raw_payload(w.get_root(ra)) == pa && value_raw_payload(w.get_root(rb)) == pb
            }) {
                return Some(StdOrdering::Equal);
            }
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            active.push((rl, rr));

            let mut i = 0usize;
            let result = loop {
                let cur_l = value_as_raw_ptr(w.get_root(rl)).cast::<ArrayObject>();
                let cur_r = value_as_raw_ptr(w.get_root(rr)).cast::<ArrayObject>();
                let (len_a, sta) = unsafe { snapshot_array_len_and_storage(cur_l) };
                let (len_b, stb) = unsafe { snapshot_array_len_and_storage(cur_r) };
                let common = len_a.min(len_b);
                if i >= common {
                    break Some(len_a.cmp(&len_b));
                }
                let da = unsafe { array_storage_data_ptr(sta.addr().as_ptr().cast::<u8>()) };
                let db = unsafe { array_storage_data_ptr(stb.addr().as_ptr().cast::<u8>()) };
                let ea = unsafe { (*da.add(i)).get_relaxed() };
                let eb = unsafe { (*db.add(i)).get_relaxed() };
                match unsafe {
                    compare_structural_depth(w, compare_iface, ea, eb, active, true, depth + 1)
                } {
                    Some(StdOrdering::Equal) => i += 1,
                    other => break other,
                }
            };

            active.pop();
            w.pop_roots_to(mark);
            result
        }
        Some(ObjectLayout::Instance) => {
            let pa = value_raw_payload(lhs);
            let pb = value_raw_payload(rhs);
            if pa == 0 || pb == 0 {
                return Some(StdOrdering::Equal);
            }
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
            if ca != cb {
                let ta_raw = unsafe { ca.as_ref().type_tag().raw() };
                let tb_raw = unsafe { cb.as_ref().type_tag().raw() };
                return Some(ta_raw.cmp(&tb_raw));
            }
            if active.iter().any(|&(ra, rb)| {
                value_raw_payload(w.get_root(ra)) == pa && value_raw_payload(w.get_root(rb)) == pb
            }) {
                return Some(StdOrdering::Equal);
            }
            let ca_ref = unsafe { ca.as_ref() };
            let type_args = usize::from(*ca_ref.type_args());
            let field_count = usize::from(*ca_ref.field_count());

            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            active.push((rl, rr));

            let mut result = Some(StdOrdering::Equal);
            for i in 0..field_count {
                let cur_l = value_as_raw_ptr(w.get_root(rl));
                let cur_r = value_as_raw_ptr(w.get_root(rr));
                let fl = unsafe { (*instance_slots_ptr(cur_l).add(type_args + i)).get_relaxed() };
                let fr = unsafe { (*instance_slots_ptr(cur_r).add(type_args + i)).get_relaxed() };
                match unsafe {
                    compare_structural_depth(w, compare_iface, fl, fr, active, true, depth + 1)
                } {
                    Some(StdOrdering::Equal) => {}
                    other => {
                        result = other;
                        break;
                    }
                }
            }

            active.pop();
            w.pop_roots_to(mark);
            result
        }
        _ => Some(StdOrdering::Equal),
    }
}

/// Structural default three-way comparison (`baml._compare_structural_default`),
/// returning a `baml.ops.Ordering` enum variant (`Less` / `Equal` / `Greater`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_compare_structural_default(
    worker: *mut OSWorker,
    ordering_enum: Option<ThinPtr<EnumObject>>,
    compare_iface: Option<ThinPtr<InterfaceObject>>,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let lhs = value_from_parts(lhs_hdr, lhs_pay);
    let rhs = value_from_parts(rhs_hdr, rhs_pay);
    let mut active = Vec::new();
    let res = match unsafe {
        compare_structural_depth(w, compare_iface, lhs, rhs, &mut active, false, 0)
    } {
        Some(ord) => ordering_to_baml_value(w, ordering_enum, ord),
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

#[inline]
fn push_framed_hash_bytes(buf: &mut Vec<u8>, tag_byte: u8, bytes: &[u8]) {
    buf.push(tag_byte);
    buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    buf.extend_from_slice(bytes);
}

unsafe fn flush_hash_bytes(
    w: &mut OSWorker,
    r_state: usize,
    hasher_iface: Option<ThinPtr<InterfaceObject>>,
    buf: &mut Vec<u8>,
) -> bool {
    if buf.is_empty() {
        return true;
    }
    let bytes_val = w.alloc_bytes_val(buf);
    buf.clear();
    let cur_state = w.get_root(r_state);
    let _ = unsafe { virtual_call(w, cur_state, hasher_iface, 0, &[bytes_val]) };
    !w.has_exception()
}

unsafe fn new_default_hasher_via_class(w: &mut OSWorker) -> Value {
    let Some(cls) = w.runtime().default_hasher_class() else {
        return Value::NULL;
    };
    let cls_ref = unsafe { cls.as_ref() };
    let methods = unsafe { cls_ref.methods().as_slice_unchecked() };
    for (mname, func) in methods {
        if &**mname == "new" {
            let fn_ptr = unsafe { func.as_ref().entry.as_ptr().as_ptr().cast_const() };
            let new_fn: unsafe extern "C" fn(*mut OSWorker, *const Value, *mut Value) =
                unsafe { std::mem::transmute(fn_ptr) };
            let mut out = Value::NULL;
            unsafe { new_fn(w, ptr::null(), &raw mut out) };
            return out;
        }
    }
    Value::NULL
}

unsafe fn finish_default_hasher_via_class(w: &mut OSWorker, hasher: Value) -> Value {
    let Some(cls) = w.runtime().default_hasher_class() else {
        return Value::int(0);
    };
    let cls_ref = unsafe { cls.as_ref() };
    let methods = unsafe { cls_ref.methods().as_slice_unchecked() };
    for (mname, func) in methods {
        if &**mname == "_finish" {
            let fn_ptr = unsafe { func.as_ref().entry.as_ptr().as_ptr().cast_const() };
            let finish_fn: unsafe extern "C" fn(*mut OSWorker, *const Value, *mut Value) =
                unsafe { std::mem::transmute(fn_ptr) };
            let argv = [hasher];
            let mut out = Value::NULL;
            unsafe { finish_fn(w, argv.as_ptr(), &raw mut out) };
            return out;
        }
    }
    Value::int(0)
}

#[allow(clippy::too_many_arguments)]
unsafe fn hash_structural_depth(
    w: &mut OSWorker,
    hasher_iface: Option<ThinPtr<InterfaceObject>>,
    equals_iface: Option<ThinPtr<InterfaceObject>>,
    val: Value,
    r_state: usize,
    buf: &mut Vec<u8>,
    active: &mut Vec<usize>,
    allow_custom: bool,
    depth: usize,
) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        crate::reflect::throw_user_panic(w, "Cannot hash a cyclic value");
        return false;
    }

    let layout = unsafe { value_layout(val) };
    let is_heap_container = matches!(
        layout,
        Some(
            ObjectLayout::Cell
                | ObjectLayout::Array
                | ObjectLayout::Map
                | ObjectLayout::Instance
                | ObjectLayout::Tuple
        )
    );

    let mark = w.root_mark();
    let r_val = if is_heap_container {
        let p = value_raw_payload(val);
        if p != 0
            && active
                .iter()
                .any(|&r| value_raw_payload(w.get_root(r)) == p)
        {
            crate::reflect::throw_user_panic(w, "Cannot hash a cyclic value");
            return false;
        }
        let rv = w.push_root(val);
        active.push(rv);
        Some(rv)
    } else {
        None
    };

    let finish_scope = |w: &mut OSWorker, active: &mut Vec<usize>, ok: bool| -> bool {
        if r_val.is_some() {
            active.pop();
        }
        w.pop_roots_to(mark);
        ok
    };

    if layout == Some(ObjectLayout::Cell) {
        let ptr = value_as_raw_ptr(val).cast::<CellObject>();
        let inner = unsafe { (*ptr).value.get_relaxed() };
        let ok = unsafe {
            hash_structural_depth(
                w,
                hasher_iface,
                equals_iface,
                inner,
                r_state,
                buf,
                active,
                allow_custom,
                depth + 1,
            )
        };
        return finish_scope(w, active, ok);
    }

    // Honor custom `baml.ops.Equals.hash` overrides on nested nominal values.
    if allow_custom
        && matches!(
            layout,
            Some(ObjectLayout::Instance | ObjectLayout::RustInstance | ObjectLayout::EnumVariant)
        )
        && let Some(hash_idx) = find_equals_hash_method_idx(equals_iface)
        && let Some(fn_ptr) =
            unsafe { resolve_custom_interface_method(w, val, equals_iface, hash_idx) }
    {
        let r_val_call = r_val.unwrap_or_else(|| w.push_root(val));
        if !unsafe { flush_hash_bytes(w, r_state, hasher_iface, buf) } {
            return finish_scope(w, active, false);
        }
        let cur_val = w.get_root(r_val_call);
        let cur_state = w.get_root(r_state);
        let _ = unsafe { invoke_trampoline_rooted(w, fn_ptr, &[cur_val, cur_state]) };
        return finish_scope(w, active, !w.has_exception());
    }

    if val.is_null() {
        buf.push(0);
        return finish_scope(w, active, true);
    }
    if let Some(i) = val.as_int() {
        push_framed_hash_bytes(buf, 1, &i.to_le_bytes());
        return finish_scope(w, active, true);
    }
    if let Some(b) = val.as_boolean() {
        buf.push(2);
        buf.push(u8::from(b));
        return finish_scope(w, active, true);
    }
    if let Some(f) = val.as_float() {
        let bits = if f.is_nan() {
            f64::NAN.to_bits()
        } else if f == 0.0 {
            0u64
        } else {
            f.to_bits()
        };
        push_framed_hash_bytes(buf, 3, &bits.to_le_bytes());
        return finish_scope(w, active, true);
    }
    if val.is_omitted() {
        throw_panic_message(w, "Cannot hash an omitted argument");
        return finish_scope(w, active, false);
    }

    match layout {
        Some(ObjectLayout::BigInt) => {
            let bi = unsafe { bigint_to_num(val) };
            push_framed_hash_bytes(buf, 4, &bi.to_signed_bytes_le());
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice) => {
            let bytes = unsafe { read_string_bytes(val) }.unwrap_or(&[]);
            push_framed_hash_bytes(buf, 5, bytes);
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Bytes) => {
            let bytes = unsafe { read_bytes_slice(val) }.unwrap_or(&[]);
            push_framed_hash_bytes(buf, 6, bytes);
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Array) => {
            let rv = r_val.expect("array is rooted");
            let cur_arr = value_as_raw_ptr(w.get_root(rv)).cast::<ArrayObject>();
            let (len, _) = unsafe { snapshot_array_len_and_storage(cur_arr) };
            push_framed_hash_bytes(buf, 7, &(len as u64).to_le_bytes());
            let mut i = 0usize;
            while i < len {
                let cur_arr = value_as_raw_ptr(w.get_root(rv)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                if i >= cur_len {
                    break;
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if !unsafe {
                    hash_structural_depth(
                        w,
                        hasher_iface,
                        equals_iface,
                        elem,
                        r_state,
                        buf,
                        active,
                        true,
                        depth + 1,
                    )
                } {
                    return finish_scope(w, active, false);
                }
                i += 1;
            }
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Map) => {
            let rv = r_val.expect("map is rooted");
            // Snapshot live `(key, value)` pairs into roots so GC during entry hashing is safe.
            let mut entry_roots: Vec<(usize, usize)> = Vec::new();
            let cur_map = value_as_raw_ptr(w.get_root(rv)).cast::<MapObject>();
            let (entries_ptr, _) = unsafe { snapshot_map_backing(cur_map) };
            let used = unsafe {
                (&*(&raw const (*cur_map).used).cast::<AtomicU32>()).load(Ordering::Acquire)
            } as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            if cap > 0 && used > 0 {
                let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
                let limit = used.min(cap);
                let records = unsafe { map_entries_records_ptr(entries_raw) };
                let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };
                for i in 0..limit {
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec = unsafe { &*records.add(i) };
                    let rk = w.push_root(rec.key.get_relaxed());
                    let rv_item = w.push_root(rec.value.get_relaxed());
                    entry_roots.push((rk, rv_item));
                }
            }

            // Order-independent hashing: hash each `(key, value)` into its own fresh
            // `baml.hash.DefaultHasher`, sort the resulting 64-bit hashes, and frame them.
            let mut entry_hashes: Vec<u64> = Vec::with_capacity(entry_roots.len());
            for (rk, rv_item) in entry_roots {
                let entry_mark = w.root_mark();
                let entry_hasher = unsafe { new_default_hasher_via_class(w) };
                if w.has_exception() || entry_hasher.is_null() {
                    w.pop_roots_to(entry_mark);
                    return finish_scope(w, active, false);
                }
                let r_entry = w.push_root(entry_hasher);
                let mut entry_buf = Vec::new();

                let k_val = w.get_root(rk);
                let ok_k = unsafe {
                    hash_structural_depth(
                        w,
                        hasher_iface,
                        equals_iface,
                        k_val,
                        r_entry,
                        &mut entry_buf,
                        active,
                        true,
                        depth + 1,
                    )
                };
                if !ok_k {
                    w.pop_roots_to(entry_mark);
                    return finish_scope(w, active, false);
                }
                let v_val = w.get_root(rv_item);
                let ok_v = unsafe {
                    hash_structural_depth(
                        w,
                        hasher_iface,
                        equals_iface,
                        v_val,
                        r_entry,
                        &mut entry_buf,
                        active,
                        true,
                        depth + 1,
                    )
                };
                if !ok_v || !unsafe { flush_hash_bytes(w, r_entry, hasher_iface, &mut entry_buf) } {
                    w.pop_roots_to(entry_mark);
                    return finish_scope(w, active, false);
                }
                let h_val = unsafe { virtual_call(w, w.get_root(r_entry), hasher_iface, 1, &[]) };
                if w.has_exception() {
                    w.pop_roots_to(entry_mark);
                    return finish_scope(w, active, false);
                }
                let h = h_val.as_int().unwrap_or(0).cast_unsigned();
                entry_hashes.push(h);
                w.pop_roots_to(entry_mark);
            }

            entry_hashes.sort_unstable();
            let mut map_bytes = Vec::with_capacity(entry_hashes.len() * 8);
            for h in entry_hashes {
                map_bytes.extend_from_slice(&h.to_le_bytes());
            }
            push_framed_hash_bytes(buf, 8, &map_bytes);
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Instance) => {
            let rv = r_val.expect("instance is rooted");
            let cur_raw = value_as_raw_ptr(w.get_root(rv));
            let inst = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(cur_raw.cast()))
            };
            let cls_ptr = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls_ptr.as_ref() };
            let type_tag = cls_ref.type_tag().raw().cast_signed();
            let type_args = usize::from(*cls_ref.type_args());
            let field_count = usize::from(*cls_ref.field_count());

            push_framed_hash_bytes(buf, 9, &type_tag.to_le_bytes());
            buf.extend_from_slice(&(field_count as u64).to_le_bytes());

            for i in 0..field_count {
                let cur_raw = value_as_raw_ptr(w.get_root(rv));
                let field_val =
                    unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                if !unsafe {
                    hash_structural_depth(
                        w,
                        hasher_iface,
                        equals_iface,
                        field_val,
                        r_state,
                        buf,
                        active,
                        true,
                        depth + 1,
                    )
                } {
                    return finish_scope(w, active, false);
                }
            }
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::EnumVariant) => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            let type_tag = unsafe { (*ev).type_tag.raw().cast_signed() };
            let index = u64::from(unsafe { (*ev).index });
            push_framed_hash_bytes(buf, 10, &type_tag.to_le_bytes());
            buf.extend_from_slice(&index.to_le_bytes());
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Tuple) => {
            let rv = r_val.expect("tuple is rooted");
            let cur_raw = value_as_raw_ptr(w.get_root(rv));
            let tup = unsafe {
                ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(cur_raw.cast()))
            };
            let len = unsafe { *tup.as_ref().len() } as usize;
            push_framed_hash_bytes(buf, 11, &(len as u64).to_le_bytes());
            for i in 0..len {
                let cur_raw = value_as_raw_ptr(w.get_root(rv));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                if !unsafe {
                    hash_structural_depth(
                        w,
                        hasher_iface,
                        equals_iface,
                        elem,
                        r_state,
                        buf,
                        active,
                        true,
                        depth + 1,
                    )
                } {
                    return finish_scope(w, active, false);
                }
            }
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::RustInstance) => {
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let ri_ref = unsafe { ri.as_ref() };
            let cls_ref = unsafe { ri_ref.class().as_ref() };
            let type_tag = cls_ref.type_tag().raw();
            let id = lazy_identity_id(ri_ref.identity_id());
            let mut payload = [0u8; 16];
            payload[..8].copy_from_slice(&type_tag.to_le_bytes());
            payload[8..].copy_from_slice(&id.to_le_bytes());
            push_framed_hash_bytes(buf, 12, &payload);
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Future) => {
            let fut = value_as_raw_ptr(val).cast::<FutureObject>();
            let id = u64::from(lazy_identity_id_u32(unsafe { &(*fut).identity_id }));
            push_framed_hash_bytes(buf, 13, &id.to_le_bytes());
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Type) => {
            let ty_obj = unsafe { &*value_as_raw_ptr(val).cast::<TypeObject>() };
            let h = hash_canonical_ty(w, &ty_obj.ty);
            push_framed_hash_bytes(buf, 14, &h.to_le_bytes());
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::RawFunction) => {
            let addr = value_as_raw_ptr(val) as usize as u64;
            push_framed_hash_bytes(buf, 15, &addr.to_le_bytes());
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::RealizedFunction) => {
            let raw = value_as_raw_ptr(val);
            let rf = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let rf_ref = unsafe { rf.as_ref() };
            let fn_addr = rf_ref.function().addr().as_ptr() as usize as u64;
            let tas = rf_ref.type_args();
            let mut payload = Vec::with_capacity(16 + tas.len() * 8);
            payload.extend_from_slice(&fn_addr.to_le_bytes());
            payload.extend_from_slice(&(tas.len() as u64).to_le_bytes());
            for ta in tas {
                let ta_ty = unsafe { &ta.as_ref().ty };
                payload.extend_from_slice(&hash_canonical_ty(w, ta_ty).to_le_bytes());
            }
            push_framed_hash_bytes(buf, 16, &payload);
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::BoundMethod) => {
            let raw = value_as_raw_ptr(val);
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let bm_ref = unsafe { bm.as_ref() };
            let fn_addr = bm_ref.function().addr().as_ptr() as usize as u64;
            let tas = bm_ref.type_args();
            let mut payload = Vec::with_capacity(24 + tas.len() * 8);
            payload.extend_from_slice(&fn_addr.to_le_bytes());
            payload.extend_from_slice(&(tas.len() as u64).to_le_bytes());
            for ta in tas {
                let ta_ty = unsafe { &ta.as_ref().ty };
                payload.extend_from_slice(&hash_canonical_ty(w, ta_ty).to_le_bytes());
            }
            if let Some(rh) = immediate_value_hash_u64(*bm_ref.receiver()) {
                payload.push(1);
                payload.extend_from_slice(&rh.to_le_bytes());
            } else {
                payload.push(0);
            }
            push_framed_hash_bytes(buf, 17, &payload);
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::Closure) => {
            let raw = value_as_raw_ptr(val);
            let clo =
                unsafe { ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let id = lazy_identity_id(unsafe { clo.as_ref().identity_id() });
            push_framed_hash_bytes(buf, 18, &id.to_le_bytes());
            finish_scope(w, active, true)
        }
        Some(ObjectLayout::HostClosure) => {
            let raw = value_as_raw_ptr(val);
            let hc = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let handle_addr =
                ptr::from_ref::<()>(unsafe { &**hc.as_ref().handle() }) as usize as u64;
            push_framed_hash_bytes(buf, 19, &handle_addr.to_le_bytes());
            finish_scope(w, active, true)
        }
        _ => {
            throw_panic_message(w, "Value does not support structural hashing");
            finish_scope(w, active, false)
        }
    }
}

/// Structural default hashing (`baml._hash_structural_default`), feeding framed
/// structural bytes into `state: baml.hash.Hasher`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_hash_structural_default(
    worker: *mut OSWorker,
    hasher_iface: Option<ThinPtr<InterfaceObject>>,
    equals_iface: Option<ThinPtr<InterfaceObject>>,
    val_hdr: usize,
    val_pay: usize,
    state_hdr: usize,
    state_pay: usize,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(val_hdr, val_pay);
    let state = value_from_parts(state_hdr, state_pay);

    let mark = w.root_mark();
    let r_state = w.push_root(state);
    let mut buf = Vec::with_capacity(64);
    let mut active = Vec::new();

    if unsafe {
        hash_structural_depth(
            w,
            hasher_iface,
            equals_iface,
            val,
            r_state,
            &mut buf,
            &mut active,
            false,
            0,
        )
    } {
        let _ = unsafe { flush_hash_bytes(w, r_state, hasher_iface, &mut buf) };
    }
    w.pop_roots_to(mark);
}

/// Resolves the first [`ImplRuleObject`] in `iface` whose `for_ty_pattern` matches
/// `lhs` AND whose single `interface_args[0]` matches `rhs`.
unsafe fn resolve_binary_op_rule(
    w: &mut OSWorker,
    lhs: Value,
    rhs: Value,
    iface: ThinPtr<InterfaceObject>,
) -> Option<*const ImplRuleObject> {
    let iface_ref = unsafe { iface.as_ref() };

    let rule_matches = |w: &mut OSWorker, rule: &ImplRuleObject| -> bool {
        if !unsafe { matches_ty_template_head(w, lhs, &rule.for_ty_pattern, 0) } {
            return false;
        }
        let iface_args = unsafe { rule.interface_args.as_slice_unchecked() };
        iface_args.len() == 1 && unsafe { matches_ty_template_head(w, rhs, &iface_args[0], 0) }
    };

    let static_rules = unsafe { iface_ref.static_rules().as_slice_unchecked() };
    for rule in static_rules {
        if rule_matches(w, rule) {
            return Some(ptr::from_ref(rule));
        }
    }

    if let Ok(guard) = iface_ref.dynamic_rules().read()
        && let Some(table_ptr) = *guard
    {
        let table_ref = unsafe { table_ptr.as_ref() };
        for &rule_ptr in table_ref.rules() {
            let rule = unsafe { &*rule_ptr.as_ref() };
            if rule_matches(w, rule) {
                return Some(ptr::from_ref(rule));
            }
        }
    }

    None
}

/// Evaluates `BigInt` binary op `op_tag` (`0..=9`), throwing the matching BAML panic
/// on division by zero or negative bit shift.
fn eval_bigint_binary_op(w: &mut OSWorker, op_tag: i64, a: BigInt, b: BigInt) -> Value {
    let zero = BigInt::from(0);
    let res = match op_tag {
        0 => a + b,
        1 => a - b,
        2 => a * b,
        3 => {
            if b == zero {
                throw_panic_message(w, "DivisionByZero: integer division by zero");
                return Value::NULL;
            }
            a / b
        }
        4 => {
            if b == zero {
                throw_panic_message(w, "DivisionByZero: integer division by zero");
                return Value::NULL;
            }
            a % b
        }
        5 => a & b,
        6 => a | b,
        7 => a ^ b,
        8 => {
            if b.sign() == Sign::Minus {
                throw_panic_message(w, "NegativeBitShift: negative shift count");
                return Value::NULL;
            }
            let sh = usize::try_from(&b).unwrap_or(usize::MAX);
            a << sh
        }
        9 => {
            if b.sign() == Sign::Minus {
                throw_panic_message(w, "NegativeBitShift: negative shift count");
                return Value::NULL;
            }
            match usize::try_from(&b) {
                Ok(sh) if (sh as u64) < a.bits() => a >> sh,
                _ => {
                    if a.sign() == Sign::Minus {
                        BigInt::from(-1)
                    } else {
                        zero
                    }
                }
            }
        }
        _ => return Value::NULL,
    };
    alloc_num_bigint(w, &res)
}

/// Open-world double-dispatch binary operator (`baml.ops.__dispatch_binary`).
///
/// `op_tag`: `0=Add, 1=Subtract, 2=Multiply, 3=Divide, 4=Remainder,
///            5=BitAnd, 6=BitOr, 7=BitXor, 8=ShiftLeft, 9=ShiftRight`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_dispatch_binary_op(
    worker: *mut OSWorker,
    op_ifaces: *const Option<ThinPtr<InterfaceObject>>,
    op_tag: i64,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let lhs = unwrap_cells(value_from_parts(lhs_hdr, lhs_pay))
        .unwrap_or_else(|| value_from_parts(lhs_hdr, lhs_pay));
    let rhs = unwrap_cells(value_from_parts(rhs_hdr, rhs_pay))
        .unwrap_or_else(|| value_from_parts(rhs_hdr, rhs_pay));

    let write_res = |val: Value| {
        if !out.is_null() {
            unsafe { *out = val };
        }
    };

    // Path 1: Built-in primitive pairs (`int`, `float`, `bigint`, `string`).
    if (0..=9).contains(&op_tag) {
        if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
            let val = match op_tag {
                0 => Value::int(a.wrapping_add(b)),
                1 => Value::int(a.wrapping_sub(b)),
                2 => Value::int(a.wrapping_mul(b)),
                3 => {
                    if b == 0 {
                        throw_panic_message(w, "DivisionByZero: integer division by zero");
                        write_res(Value::NULL);
                        return;
                    }
                    Value::int(a.wrapping_div(b))
                }
                4 => {
                    if b == 0 {
                        throw_panic_message(w, "DivisionByZero: integer division by zero");
                        write_res(Value::NULL);
                        return;
                    }
                    Value::int(a.wrapping_rem(b))
                }
                5 => Value::int(a & b),
                6 => Value::int(a | b),
                7 => Value::int(a ^ b),
                8 => {
                    if b < 0 {
                        throw_panic_message(w, "NegativeBitShift: negative shift count");
                        write_res(Value::NULL);
                        return;
                    }
                    if b >= 64 {
                        Value::int(0)
                    } else {
                        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                        Value::int(a.wrapping_shl(b as u32))
                    }
                }
                9 => {
                    if b < 0 {
                        throw_panic_message(w, "NegativeBitShift: negative shift count");
                        write_res(Value::NULL);
                        return;
                    }
                    if b >= 64 {
                        Value::int(if a < 0 { -1 } else { 0 })
                    } else {
                        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                        Value::int(a.wrapping_shr(b as u32))
                    }
                }
                _ => unreachable!(),
            };
            write_res(val);
            return;
        }
        let l_is_float = lhs.as_float().is_some();
        let r_is_float = rhs.as_float().is_some();
        let l_is_int = lhs.as_int().is_some();
        let r_is_int = rhs.as_int().is_some();
        if op_tag <= 4 && ((l_is_float && (r_is_float || r_is_int)) || (l_is_int && r_is_float)) {
            let a = primitive_val_as_f64(lhs);
            let b = primitive_val_as_f64(rhs);
            let res = match op_tag {
                0 => a + b,
                1 => a - b,
                2 => a * b,
                3 => a / b,
                4 => a % b,
                _ => unreachable!(),
            };
            write_res(Value::float(res));
            return;
        }
        let ll = unsafe { value_layout(lhs) };
        let rl = unsafe { value_layout(rhs) };
        let l_is_bi = ll == Some(ObjectLayout::BigInt);
        let r_is_bi = rl == Some(ObjectLayout::BigInt);
        if (l_is_bi && (r_is_bi || r_is_int)) || (l_is_int && r_is_bi) {
            let a = if let Some(i) = lhs.as_int() {
                BigInt::from(i)
            } else {
                unsafe { bigint_to_num(lhs) }
            };
            let b = if let Some(i) = rhs.as_int() {
                BigInt::from(i)
            } else {
                unsafe { bigint_to_num(rhs) }
            };
            let val = eval_bigint_binary_op(w, op_tag, a, b);
            write_res(val);
            return;
        }
        if op_tag == 0
            && matches!(
                ll,
                Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice)
            )
            && matches!(
                rl,
                Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice)
            )
        {
            let val = unsafe { string_concat(w, lhs, rhs) };
            write_res(val);
            return;
        }
    }

    // Path 2: Interface impl resolution for classes/enums/custom types.
    if (0..=9).contains(&op_tag) && !op_ifaces.is_null() {
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        let iface_opt = unsafe { *op_ifaces.add(op_tag as usize) };
        if let Some(iface_ptr) = iface_opt
            && let Some(rule_ptr) = unsafe { resolve_binary_op_rule(w, lhs, rhs, iface_ptr) }
        {
            let rule = unsafe { &*rule_ptr };
            let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
            let iface_ref = unsafe { iface_ptr.as_ref() };
            let fn_ptr = rule_methods
                .first()
                .and_then(Option::as_ref)
                .map(|m| unsafe { m.function.as_ref().entry.as_ptr().as_ptr().cast_const() })
                .or_else(|| {
                    iface_ref
                        .methods()
                        .first()
                        .and_then(|m| m.default_fn)
                        .map(|f| unsafe { f.as_ref().entry.as_ptr().as_ptr().cast_const() })
                });
            if let Some(p) = fn_ptr {
                let res = unsafe { invoke_trampoline_rooted(w, p.cast::<c_void>(), &[lhs, rhs]) };
                write_res(res);
                return;
            }
        }
    }

    throw_panic_message(
        w,
        &format!("UnresolvedVirtualCall: baml.ops.__dispatch_binary(op_tag={op_tag})"),
    );
    write_res(Value::NULL);
}

/// Evaluates a compound parametric `TyTemplate<TypeHead>` (containing `TypeArgRef`
/// or `AssociatedTypeProjection`) at `ty_idx` against the caller frame's
/// `type_args[0..ntypeargs]` using `baml_type::TyTemplate::substitute`, allocating
/// the resulting [`TypeObject`] on the GC heap and writing it to `*out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_eval_type_template(
    worker: *mut OSWorker,
    ty_idx: usize,
    type_args_ptr: *const Value,
    ntypeargs: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mut bound = Vec::with_capacity(ntypeargs);
    if !type_args_ptr.is_null() {
        for i in 0..ntypeargs {
            let tv = unsafe { *type_args_ptr.add(i) };
            bound.push(crate::reflect::read_type_ty(tv).unwrap_or(RealizedTy::Unknown));
        }
    }
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let realized = ctx
        .program()
        .and_then(|p| p.type_template(ty_idx))
        .and_then(|tmpl| tmpl.substitute(&bound, &ctx).ok())
        .or_else(|| {
            ctx.program()
                .and_then(|p| p.type_object(ty_idx))
                .map(|p| unsafe { p.as_ref().ty.clone() })
        })
        .unwrap_or(RealizedTy::Unknown);
    let val = crate::reflect::alloc_type_val(w, realized);
    if !out.is_null() {
        unsafe { *out = val };
    }
}
