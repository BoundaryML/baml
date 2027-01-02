//! Core runtime operations and cross-platform C-ABI helpers for Cranelift-compiled BAML code:
//! - Strings (`SmallStringObject`, `StringObject`, `StringSliceObject`).
//! - Wait-free `ArrayObject` reads + lock-serialized writes with optimistic pre-allocation.
//! - Epoch seqlock `MapObject` reads (inline linear scan `<= 8`, open-addressed index `> 8`)
//!   + lock-serialized writes with optimistic pre-allocation.
//! - Non-moving `ThinArc<[u8]>` `BytesObject` (`uint8array`).
//! - Arbitrary-precision two's-complement `BigIntObject`.
//! - Structural equality, runtime type tests (`RealizedTy<TypeHead>`), open-world virtual
//!   dispatch (`InterfaceObject` / `ImplRuleObject`), exceptions, and core I/O.

use std::{
    ffi::c_void,
    hash::{DefaultHasher, Hasher},
    ptr::{self, NonNull},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering, fence},
    },
};

use baml_type::{RealizedTy, TyTemplate, normalize::TypeContext as _, template::SubstituteError};
use bex2_abi::{
    ARRAY_STORAGE_LARGE_MIN_CAPACITY, BigintOp, CLASS_HOOK_EQ, CLASS_HOOK_FROM_JSON,
    CLASS_HOOK_HASH, CLASS_HOOK_TO_JSON, CLASS_HOOK_TO_STRING, OSWorker, RtError, RtPanic, RtTrap,
    TAG_OBJ_BYTES, TAG_OBJ_GENERIC, TAG_OBJ_TYPE, VirtualCacheEntry, VirtualFrameArgs,
    WellKnownClass, array_storage_data_ptr, bigint_limbs_ptr, enum_variant_to_value, fnv1a_32,
    instance_slots_ptr, lookup_class_hook_ptr, map_entries_hashes_ptr_raw, map_entries_records_ptr,
    map_index_slots_ptr, small_string_as_str, string_object_as_str, string_slice_as_str,
    tuple_data_ptr, value_as_raw_ptr, value_from_parts, value_layout, value_raw_payload, write_out,
};
use bex2_heap::ImmediateValue;
use bex2_heap_types::{
    AbiPtr, ArenaOption, ArrayObject, ArrayStorageObject, BigIntObject, BoundMethodObject,
    BytesObject, CellObject, ClassObject, ClosureObject, EnumObject, EnumVariantObject,
    FutureObject, HostClosureObject, ImplRuleObject, InstanceObject, InterfaceObject,
    MapEntriesObject, MapEntry, MapIndexObject, MapObject, Object, ObjectHeaderFlags, ObjectLayout,
    RealizedFunctionObject, Ref, RustInstanceObject, SLOT_REF_CELL, SlotRefObject,
    SmallStringObject, StringObject, StringSliceObject, ThinArc, ThinPtr, TupleObject, TypeHead,
    TypeObject, Value, atomic_load_u128_relaxed, try_lock_object, unlock_object, usize_from_u64,
};
use num_bigint::{BigInt, Sign};

pub(crate) use crate::static_materialize::HookKind;
use crate::{
    owned_value::{OwnedValue, worker_drop_sink},
    reflect::type_context::RuntimeTypeContext,
};

/// O(1) lookup of a compiled C-ABI class hook via [`crate::static_materialize::MaterializedProgram`],
/// with an immediate empty-methods exit for plain DTO classes and dynamic `reflect.Class`es,
/// and a fallback to `lookup_class_hook_ptr` when `static_program` is unset (unit tests).
#[inline]
pub(crate) fn lookup_class_hook(
    w: &OSWorker,
    cls: Ref<'_, ClassObject>,
    kind: HookKind,
) -> Option<*const u8> {
    if unsafe { cls.methods().as_slice_unchecked() }.is_empty() {
        return None;
    }
    if let Some(prog) = crate::reflect::program_of(w) {
        return prog.class_hooks(*cls.type_tag()).get(kind);
    }
    let name = match kind {
        HookKind::Eq => CLASS_HOOK_EQ,
        HookKind::Hash => CLASS_HOOK_HASH,
        HookKind::ToString => CLASS_HOOK_TO_STRING,
        HookKind::ToJson => CLASS_HOOK_TO_JSON,
        HookKind::FromJson => CLASS_HOOK_FROM_JSON,
    };
    unsafe { lookup_class_hook_ptr(cls, name) }
}

/// O(1) lookup of the well-known `baml` structural `(InterfaceObject, method_idx)`
/// backing `kind` (`Eq`, `Hash`, `ToString`, `ToJson`, `FromJson`).
#[inline]
pub(crate) fn lookup_structural_iface(
    w: &OSWorker,
    kind: HookKind,
) -> Option<(ThinPtr<InterfaceObject>, usize)> {
    crate::reflect::program_of(w)?.structural_iface(kind)
}

/// `true` if `cls_ref` is one of the 4 concrete `baml.media` classes
/// (`Image`, `Audio`, `Pdf`, `Video`), whose default `to_string` renders only
/// the class name without exposing internal media fields.
pub(crate) fn is_concrete_media_class(cls_ref: Ref<'_, ClassObject>) -> bool {
    cls_ref.package().is_some_and(|p| unsafe {
        p.as_ref().kind
            == bex2_heap_types::PackageKind::Language(bex2_heap_types::LangPackage::Baml)
    }) && cls_ref.namespace_path().as_deref() == Some("media")
        && matches!(&**cls_ref.name(), "Image" | "Audio" | "Pdf" | "Video")
}

/// True if `val` (an instance of `cls`) has either an unconditional `$hook.*`
/// adapter on `cls` OR a matching specialized/conditional `impl_rule` for the
/// corresponding `baml` structural interface.
///
/// Non-generic classes (`*cls.type_args() == 0`) never have specialized or
/// conditional structural impls, so they pay zero runtime rule lookup cost.
#[inline]
pub(crate) unsafe fn has_custom_structural_hook(
    w: &OSWorker,
    cls: Ref<'_, ClassObject>,
    val: Value,
    kind: HookKind,
) -> bool {
    if lookup_class_hook(w, cls, kind).is_some() {
        return true;
    }
    if *cls.type_args() == 0 {
        return false;
    }
    let Some((iface, method_idx)) = lookup_structural_iface(w, kind) else {
        return false;
    };
    unsafe { resolve_custom_interface_method(w, val, Some(iface), method_idx).is_some() }
}

/// Resolves a custom `baml.FromJson.from_json` hook for `(class, child_type_args)`:
/// uses the unconditional `$hook.from_json` adapter for non-generic classes, and
/// type-aware `impl_rule` matching (with a realized type-arg frame) for generic
/// classes (`*cls.type_args() > 0`).
pub(crate) unsafe fn resolve_custom_from_json_hook(
    w: &OSWorker,
    class: ThinPtr<ClassObject>,
    child_type_args: &[RealizedTy<TypeHead>],
) -> Option<(*const c_void, Vec<RealizedTy<TypeHead>>)> {
    let cls_ref = unsafe { class.as_ref() };
    if *cls_ref.type_args() == 0 {
        return lookup_class_hook(w, cls_ref, HookKind::FromJson)
            .map(|fn_ptr| (fn_ptr.cast::<c_void>(), Vec::new()));
    }
    let (iface_ptr, method_idx) = lookup_structural_iface(w, HookKind::FromJson)?;
    let self_ty = RealizedTy::Class(
        unsafe { TypeHead::new(*cls_ref.type_tag(), class.cast::<Object>()) },
        child_type_args.to_vec().into(),
    );
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let iface_ref = unsafe { iface_ptr.as_ref() };
    let iface_head = unsafe { TypeHead::new(*iface_ref.type_tag(), iface_ptr.cast::<Object>()) };
    let (rule, bindings) = ctx.resolve_implements_rule(&self_ty, iface_head, &[])?;
    let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
    let m = rule_methods
        .get(method_idx)
        .and_then(ArenaOption::as_option)?;
    let rule_fn = unsafe { m.function.as_ref().entry.as_ptr().as_ptr().cast_const() };
    let default_fn = iface_ref
        .methods()
        .get(method_idx)
        .and_then(|im| im.default_fn)
        .map(|f| unsafe { f.as_ref().entry.as_ptr().as_ptr().cast_const() });
    if default_fn == Some(rule_fn) {
        return None;
    }
    let frame_tmpls = unsafe { m.frame.as_slice_unchecked() };
    let mut realized_frame = Vec::with_capacity(frame_tmpls.len());
    for tmpl in frame_tmpls {
        let realized = tmpl.substitute(&bindings, &ctx).ok()?;
        realized_frame.push(realized);
    }
    Some((rule_fn.cast::<c_void>(), realized_frame))
}

/// Resolves a custom `baml.FromJson.from_json` hook for an enum declaration,
/// returning `None` when the enum only inherits the structural default.
pub(crate) unsafe fn resolve_custom_enum_from_json_hook(
    w: &OSWorker,
    en: ThinPtr<EnumObject>,
) -> Option<*const c_void> {
    let (iface_ptr, method_idx) = lookup_structural_iface(w, HookKind::FromJson)?;
    let en_ref = unsafe { en.as_ref() };
    let self_ty =
        RealizedTy::Enum(unsafe { TypeHead::new(*en_ref.type_tag(), en.cast::<Object>()) });
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let iface_ref = unsafe { iface_ptr.as_ref() };
    let iface_head = unsafe { TypeHead::new(*iface_ref.type_tag(), iface_ptr.cast::<Object>()) };
    let (rule, _) = ctx.resolve_implements_rule(&self_ty, iface_head, &[])?;
    let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
    let m = rule_methods
        .get(method_idx)
        .and_then(ArenaOption::as_option)?;
    let rule_fn = unsafe { m.function.as_ref().entry.as_ptr().as_ptr().cast_const() };
    let default_fn = iface_ref
        .methods()
        .get(method_idx)
        .and_then(|im| im.default_fn)
        .map(|f| unsafe { f.as_ref().entry.as_ptr().as_ptr().cast_const() });
    if default_fn == Some(rule_fn) {
        return None;
    }
    Some(rule_fn.cast::<c_void>())
}

/// Returns the class descriptor for either a BAML `Instance` or a native
/// `RustInstance`, or `None` for any other value layout.
#[inline]
pub(crate) unsafe fn instance_class_ref<'a>(val: Value) -> Option<Ref<'a, ClassObject>> {
    let raw = value_as_raw_ptr(val);
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Instance) => {
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            Some(unsafe { inst.as_ref().class().as_ref() })
        }
        Some(ObjectLayout::RustInstance) => {
            let inst = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            Some(unsafe { inst.as_ref().class().as_ref() })
        }
        _ => None,
    }
}

/// Maximum structural recursion depth for equality, formatting, and hashing (cycle guard).
pub const MAX_RECURSION_DEPTH: usize = 128;

pub(crate) use crate::display::format_value_fast;
pub use crate::display::format_value_to_string;

/// Fast-path bailout sentinel signaling that a BAML hook or virtual method must
/// execute via the zero-Rust-frame resumable driver loop in `resumable.rs`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NeedsResumable;

/// Fast-path error returned by [`hash_value_fast`].
#[derive(Debug)]
pub(crate) enum FastHashErr {
    Unhashable(String),
    NeedsResumable,
}

/// Maximum entry capacity for small-map linear-scan mode (`index == None`).
pub(crate) const SMALL_MAP_MAX_CAP: usize = 8;

/// Empty slot sentinel in `MapIndexObject::slots`.
pub(crate) const MAP_SLOT_EMPTY: u64 = 0;

/// Tombstone slot sentinel in `MapIndexObject::slots`.
pub(crate) const MAP_SLOT_TOMBSTONE: u64 = u64::MAX;

#[inline]
pub(crate) const fn pack_map_slot(hash: u32, record_idx: u32) -> u64 {
    debug_assert!(hash != 0);
    (hash as u64) | (((record_idx as u64) + 1) << 32)
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
pub(crate) const fn unpack_map_slot(slot: u64) -> (u32, usize) {
    let hash = slot as u32;
    let rec_idx = ((slot >> 32) as usize) - 1;
    (hash, rec_idx)
}

// ============================================================================
// Safepoint-Aware Container Lock Helpers (ObjectHeaderFlags::LOCKED)
// ============================================================================

/// Called where a container lock or seqlock read found a writer in progress.
/// The stackless scheduler runs one worker and never switches tasks while a
/// container lock is held, so there this means a lock was leaked.
#[inline]
#[allow(clippy::assertions_on_constants)]
fn debug_assert_not_contended() {
    debug_assert!(
        !cfg!(stackless),
        "container lock contended under the single-worker stackless scheduler"
    );
}

/// Acquires `ObjectHeaderFlags::LOCKED` on the rooted container at `root_idx`
/// using TTAS backoff, polling safepoints under contention (reloading the
/// possibly GC-relocated root address on each retry).
///
/// INVARIANT: Never allocate, trigger GC, or invoke BAML callbacks while holding the lock.
#[inline]
pub(crate) unsafe fn lock_container_rooted<T>(worker: &mut OSWorker, root_idx: usize) -> *mut T {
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
        debug_assert_not_contended();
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
pub(crate) unsafe fn unlock_container<T>(obj: *mut T) {
    unsafe { unlock_object(obj.cast::<u8>()) };
}

/// Increments `MapObject::epoch` (`Release`) and releases `ObjectHeaderFlags::LOCKED`.
#[inline]
pub(crate) unsafe fn unlock_map_bump_version(map: *mut MapObject) {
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

/// Lock-free view of a `BytesObject`'s backing byte slice as `&[AtomicU8]` (`&[]` when empty).
#[inline]
pub unsafe fn read_bytes_slice<'a>(val: Value) -> Option<&'a [AtomicU8]> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Bytes) {
        return None;
    }
    let b = unsafe { &*value_as_raw_ptr(val).cast::<BytesObject>() };
    Some(b.as_atomic_slice())
}

#[inline]
pub(crate) fn copy_atomic_bytes(slice: &[AtomicU8]) -> Vec<u8> {
    slice.iter().map(|b| b.load(Ordering::Acquire)).collect()
}

#[inline]
fn atomic_bytes_eq(a: &[AtomicU8], b: &[AtomicU8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| x.load(Ordering::Acquire) == y.load(Ordering::Acquire))
}

#[inline]
pub(crate) fn atomic_bytes_cmp(a: &[AtomicU8], b: &[AtomicU8]) -> std::cmp::Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = x.load(Ordering::Acquire).cmp(&y.load(Ordering::Acquire));
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

#[inline]
pub(crate) fn fnv1a_32_atomic(bytes: &[AtomicU8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in bytes {
        hash ^= u32::from(b.load(Ordering::Acquire));
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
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
        ObjectLayout::SmallString => {
            let s = unsafe { &*ptr.cast::<SmallStringObject>() };
            fnv1a_32(small_string_as_str(s).as_bytes())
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
pub(crate) const fn fold_hash_u32(h: u64) -> u32 {
    let folded = (h as u32) ^ ((h >> 32) as u32);
    if folded == 0 { 1 } else { folded }
}

pub(crate) use bex2_abi::{
    lazy_object_identity_id as lazy_identity_id,
    lazy_object_identity_id_u32 as lazy_identity_id_u32,
};

pub(crate) fn substitute_template_ty(
    w: &OSWorker,
    tt: &TyTemplate<TypeHead>,
    type_args: &[RealizedTy<TypeHead>],
) -> RealizedTy<TypeHead> {
    try_substitute(w, tt, type_args).unwrap_or(RealizedTy::Unknown)
}

fn try_substitute(
    w: &OSWorker,
    tt: &TyTemplate<TypeHead>,
    type_args: &[RealizedTy<TypeHead>],
) -> Result<RealizedTy<TypeHead>, SubstituteError> {
    tt.substitute(type_args, &RuntimeTypeContext::from_worker(w))
}

type SubstituteFn = fn(
    &OSWorker,
    &TyTemplate<TypeHead>,
    &[RealizedTy<TypeHead>],
) -> Result<RealizedTy<TypeHead>, SubstituteError>;

/// How [`substitute_field_ty`] reduces an associated type.
///
/// Reducing one looks up impls, which links most of the type algebra. The
/// JSON decoder is in every wasm program, so there this starts empty and
/// `program.o` installs it when a reachable class has such a field.
static REDUCE_FIELD_PROJECTION: Mutex<Option<SubstituteFn>> =
    Mutex::new(if cfg!(target_family = "wasm") {
        None
    } else {
        Some(try_substitute)
    });

/// Lets the decoder reduce associated types in class fields.
pub fn install_field_projections() {
    *REDUCE_FIELD_PROJECTION
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(try_substitute);
}

/// [`substitute_template_ty`] for a class field the JSON decoder reads.
///
/// # Panics
///
/// If the field names an associated type and the compiler did not link the
/// part that reduces one.
pub(crate) fn substitute_field_ty(
    w: &OSWorker,
    tt: &TyTemplate<TypeHead>,
    type_args: &[RealizedTy<TypeHead>],
) -> RealizedTy<TypeHead> {
    tt.substitute_via(type_args, &|projection| {
        let reduce = REDUCE_FIELD_PROJECTION
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expect("compiler bug: a decoded field has an associated type, but its reduction is not linked");
        reduce(w, projection, type_args)
    })
    .unwrap_or(RealizedTy::Unknown)
}

/// Hashes the same bytes on 32-bit and 64-bit targets. Derived `Hash` writes
/// enum discriminants and lengths as `usize`.
struct PortableHasher(DefaultHasher);

impl Hasher for PortableHasher {
    fn finish(&self) -> u64 {
        self.0.finish()
    }
    fn write(&mut self, bytes: &[u8]) {
        self.0.write(bytes);
    }
    fn write_usize(&mut self, n: usize) {
        self.0.write_u64(n as u64);
    }
    fn write_isize(&mut self, n: isize) {
        self.0.write_i64(n as i64);
    }
}

/// 64-bit hash of a [`RealizedTy<TypeHead>`]: types that are
/// [`canonical_types_eq`] have one hash, the same on every target.
pub(crate) fn hash_canonical_ty(w: &OSWorker, ty: &RealizedTy<TypeHead>) -> u64 {
    let mut hasher = PortableHasher(DefaultHasher::new());
    RuntimeTypeContext::from_worker(w).hash_canonical(ty.as_ty(), &mut hasher);
    hasher.finish()
}

/// Canonical equivalence check for two [`RealizedTy<TypeHead>`] values.
pub(crate) fn canonical_types_eq(
    w: &OSWorker,
    a: &RealizedTy<TypeHead>,
    b: &RealizedTy<TypeHead>,
) -> bool {
    RuntimeTypeContext::from_worker(w).equivalent(a.as_ty(), b.as_ty())
}

/// Returns the method index of `"hash"` on `baml.ops.Equals`, if present.
#[inline]
pub(crate) fn find_equals_hash_method_idx(
    w: &OSWorker,
    equals_iface: Option<ThinPtr<InterfaceObject>>,
) -> Option<usize> {
    let iface_ptr = equals_iface?;
    let (hash_iface, method_idx) = lookup_structural_iface(w, HookKind::Hash)?;
    (hash_iface == iface_ptr).then_some(method_idx)
}

/// Hashes an immediate primitive receiver (for `BoundMethod`), returning `None`
/// for heap-allocated receivers (whose equality is pointer identity).
#[inline]
pub(crate) fn immediate_value_hash_u64(val: Value) -> Option<u64> {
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

/// Computes a GC-stable non-zero 32-bit hash for a non-hooked [`Value`].
///
/// Bails with [`FastHashErr::NeedsResumable`] on the first class/Rust instance
/// carrying a custom `baml.ops.Equals.hash` hook so the resumable driver can
/// invoke it with zero Rust frames on the stack.
pub(crate) unsafe fn hash_value_fast(w: &mut OSWorker, val: Value) -> Result<u32, FastHashErr> {
    let mut active = Vec::new();
    unsafe { hash_value_depth_fast(w, val, &mut active, 0) }
}

/// Computes a GC-stable non-zero 32-bit hash for a map key [`Value`] without hooks.
pub unsafe fn hash_value(w: &mut OSWorker, val: Value) -> Result<u32, String> {
    match unsafe { hash_value_fast(w, val) } {
        Ok(h) => Ok(h),
        Err(FastHashErr::Unhashable(msg)) => Err(msg),
        Err(FastHashErr::NeedsResumable) => {
            Err("TypeError: custom Hash hook requires resumable dispatch".to_string())
        }
    }
}

pub(crate) unsafe fn hash_value_depth_fast(
    w: &mut OSWorker,
    val: Value,
    active: &mut Vec<usize>,
    depth: usize,
) -> Result<u32, FastHashErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(FastHashErr::Unhashable(
            "TypeError: maximum recursion depth exceeded while hashing key".to_string(),
        ));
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
        return Err(FastHashErr::Unhashable(format!(
            "TypeError: value with tag {:?} is not hashable",
            val.header().type_tag()
        )));
    };
    match layout {
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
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
            if has_custom_hash(w, val) {
                return Err(FastHashErr::NeedsResumable);
            }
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
                u64::from(fnv1a_32_atomic(bytes)) ^ (bytes.len() as u64),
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
                let eh = match unsafe { hash_value_depth_fast(w, elem, active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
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
                return Err(FastHashErr::Unhashable(
                    "TypeError: cannot hash a cyclic instance".to_string(),
                ));
            }
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls.as_ref() };

            if unsafe { has_custom_structural_hook(w, cls_ref, val, HookKind::Hash) } {
                return Err(FastHashErr::NeedsResumable);
            }

            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            active.push(r_inst);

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
                let fh = match unsafe { hash_value_depth_fast(w, field_val, active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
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
                return Err(FastHashErr::Unhashable(
                    "TypeError: cannot hash a cyclic cell".to_string(),
                ));
            }
            let mark = w.root_mark();
            let r_cell = w.push_root(val);
            active.push(r_cell);
            let cell = value_as_raw_ptr(val).cast::<CellObject>();
            let inner = unsafe { (*cell).value.get_relaxed() };
            let res = unsafe { hash_value_depth_fast(w, inner, active, depth + 1) };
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
                return Err(FastHashErr::Unhashable(
                    "TypeError: cannot hash a cyclic array".to_string(),
                ));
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
                let eh = match unsafe { hash_value_depth_fast(w, elem, active, depth + 1) } {
                    Ok(h) => u64::from(h),
                    Err(err) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(err);
                    }
                };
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
                return Err(FastHashErr::Unhashable(
                    "TypeError: cannot hash a cyclic map".to_string(),
                ));
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);

            let raw_entries = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let entry_roots: Vec<(usize, usize)> = raw_entries
                .into_iter()
                .map(|(k, v, _)| (w.push_root(k), w.push_root(v)))
                .collect();

            let mut sum_acc: u64 = 0;
            let mut xor_acc: u64 = 0;
            let count = entry_roots.len() as u64;
            for (rk, rv) in entry_roots {
                let kh =
                    match unsafe { hash_value_depth_fast(w, w.get_root(rk), active, depth + 1) } {
                        Ok(h) => u64::from(h),
                        Err(err) => {
                            active.pop();
                            w.pop_roots_to(mark);
                            return Err(err);
                        }
                    };
                let vh =
                    match unsafe { hash_value_depth_fast(w, w.get_root(rv), active, depth + 1) } {
                        Ok(h) => u64::from(h),
                        Err(err) => {
                            active.pop();
                            w.pop_roots_to(mark);
                            return Err(err);
                        }
                    };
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

            if unsafe { has_custom_structural_hook(w, cls_ref, val, HookKind::Hash) } {
                return Err(FastHashErr::NeedsResumable);
            }

            let tag_raw = cls_ref.type_tag().raw();
            let cls_seed = if tag_raw != 0 {
                tag_raw
            } else {
                u64::from(fnv1a_32(cls_ref.name().as_bytes()))
            };
            let payload = ri_ref.payload();
            let key_bits = if let Some(hash_fn) = payload.vtable().and_then(|v| v.hash_fn) {
                unsafe { hash_fn(payload.data().cast_const()) }
            } else {
                lazy_identity_id(ri_ref.identity_id())
            };
            Ok(fold_hash_u32(splitmix64(
                0x3c6e_f372_fe94_f82b ^ cls_seed ^ key_bits.rotate_left(17),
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
        other => Err(FastHashErr::Unhashable(format!(
            "TypeError: value with layout {other:?} is not hashable"
        ))),
    }
}

#[inline]
pub(crate) const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Concatenates two BAML strings into a newly allocated `SmallStringObject` (<= 29B)
/// or `StringObject` (> 29B).
fn check_wasm_string_budget(total: usize) {
    #[cfg(target_family = "wasm")]
    {
        let max_bytes =
            bex2_heap::max_heap_bytes().max(bex2_heap::va_arena::WASM_MIN_MAX_HEAP_BYTES);
        if total > max_bytes {
            bex2_heap::va_arena::heap_exhausted(
                "heap",
                format_args!("string allocation of {total} bytes exceeds limit"),
            );
        }
    }
    #[cfg(not(target_family = "wasm"))]
    let _ = total;
}

fn try_alloc_string_buf(total: usize) -> String {
    check_wasm_string_budget(total);
    let mut s = String::new();
    if s.try_reserve_exact(total).is_err() {
        bex2_heap::va_arena::heap_exhausted(
            "heap",
            format_args!("string allocation of {total} bytes failed"),
        );
    }
    s
}

pub unsafe fn string_concat(w: &mut OSWorker, a: Value, b: Value) -> Value {
    let sa = unsafe { read_str(a).unwrap_or("") };
    let sb = unsafe { read_str(b).unwrap_or("") };
    let total = sa.len().checked_add(sb.len()).unwrap_or_else(|| {
        bex2_heap::va_arena::heap_exhausted("heap", format_args!("string length overflow"))
    });
    if total <= SmallStringObject::MAX_LEN {
        let mut buf = [0u8; SmallStringObject::MAX_LEN];
        buf[..sa.len()].copy_from_slice(sa.as_bytes());
        buf[sa.len()..total].copy_from_slice(sb.as_bytes());
        let combined = std::str::from_utf8(&buf[..total]).unwrap_or("");
        return w.alloc_string_val(combined);
    }
    let mut combined = try_alloc_string_buf(total);
    combined.push_str(sa);
    combined.push_str(sb);
    w.alloc_string_val(&combined)
}

/// Reads a `SMOL_STRING`, `STRING`, or `STRING_SLICE` value as `(&str, char_count)`,
/// using the stored `char_len` for heap strings/slices and an ASCII fast path for `SmallString`.
#[inline]
unsafe fn read_str_and_char_len<'a>(val: Value) -> Option<(&'a str, usize)> {
    let layout = unsafe { value_layout(val) }?;
    let ptr = value_as_raw_ptr(val);
    match layout {
        ObjectLayout::SmallString => {
            let s = unsafe { small_string_as_str(&*ptr.cast::<SmallStringObject>()) };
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
        ObjectLayout::SmallString => {
            let s = unsafe { small_string_as_str(&*ptr.cast::<SmallStringObject>()) };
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
        ObjectLayout::SmallString => {
            let s = unsafe { &*ptr.cast::<SmallStringObject>() };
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
/// Allocates a `SmallStringObject` for slices `<= 29` bytes, or a `StringSliceObject`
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

    if byte_len <= SmallStringObject::MAX_LEN {
        let mut buf = [0u8; SmallStringObject::MAX_LEN];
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

/// Splits a BAML string into an array of single-character `SmallStringObject`s in O(N).
pub unsafe fn string_chars(w: &mut OSWorker, val: Value) -> Value {
    let str_ty = w.sentinels().string_type;
    let Some((_, char_count)) = (unsafe { read_str_and_char_len(val) }) else {
        return w.alloc_array_val(0, str_ty);
    };
    if char_count == 0 {
        return w.alloc_array_val(0, str_ty);
    }

    let mark = w.root_mark();
    let r_str = w.push_root(val);
    let arr_val = w.alloc_array_val(char_count, str_ty);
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
        let s = f.to_string();
        if s.contains('.') { s } else { format!("{s}.0") }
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
            let len =
                unsafe { (&*(&raw const (*obj).len).cast::<AtomicU64>()).load(Ordering::Acquire) };
            #[allow(clippy::cast_possible_wrap)]
            {
                len as i64
            }
        }
        _ => 0,
    }
}

#[inline]
pub(crate) fn resolve_array_index(len: usize, index: i64) -> Option<usize> {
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
        let slice = obj.as_atomic_slice();
        let len = slice.len();
        let Some(idx) = resolve_array_index(len, index) else {
            w.throw_panic(RtPanic::IndexOutOfBounds {
                index,
                length: i64::try_from(len).unwrap_or(i64::MAX),
            });
            return Value::NULL;
        };
        let byte = slice[idx].load(Ordering::Acquire);
        return Value::int(i64::from(byte));
    }
    if layout != Some(ObjectLayout::Array) {
        w.throw_panic(RtPanic::UserPanic("IndexOutOfBounds: expected array"));
        return Value::NULL;
    }
    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    let (len, st) = unsafe { snapshot_array_len_and_storage(obj) };
    let Some(idx) = resolve_array_index(len, index) else {
        w.throw_panic(RtPanic::IndexOutOfBounds {
            index,
            length: i64::try_from(len).unwrap_or(i64::MAX),
        });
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
            OwnedValue::new(val).drop_with(&mut worker_drop_sink(w));
            w.throw_panic(RtPanic::UserPanic(
                "TypeError: uint8array index assignment requires int",
            ));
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
            let obj_ref = unsafe { &*obj };
            if unsafe { obj_ref.is_unique_locked() } {
                obj_ref.as_atomic_slice()[idx].store(byte, Ordering::Release);
            } else {
                // STW-deferred copy-on-write when the backing `ThinArc<[u8]>` is shared.
                let mut owned = copy_atomic_bytes(obj_ref.as_atomic_slice());
                owned[idx] = byte;
                let new_arc = ThinArc::<[u8]>::from(owned.as_slice());
                old_arc = unsafe { obj_ref.swap_arc_locked(new_arc) };
            }
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            if let Some(old) = old_arc {
                w.heap().retire_cow_bytes(old);
                if w.heap().should_collect_for_external() {
                    w.collect_minor(0);
                } else {
                    w.poll_safepoint();
                }
            }
            return;
        }

        // Release LOCKED BEFORE allocating exception string!
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        w.throw_panic(RtPanic::IndexOutOfBounds {
            index,
            length: i64::try_from(len).unwrap_or(i64::MAX),
        });
        return;
    }
    if layout != Some(ObjectLayout::Array) {
        OwnedValue::new(val).drop_with(&mut worker_drop_sink(w));
        w.throw_panic(RtPanic::UserPanic("IndexOutOfBounds: expected array"));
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
        let cur_val = OwnedValue::new(w.get_root(r_val)).store_into();
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
        unsafe {
            w.heap().store_slot(w.no_gc(), &*data.add(idx), cur_val);
            unlock_container(obj);
        }
        w.pop_roots_to(mark);
        return;
    }

    // Release LOCKED BEFORE dropping unconsumed value and allocating exception string!
    let unconsumed = w.get_root(r_val);
    unsafe { unlock_container(obj) };
    w.pop_roots_to(mark);
    OwnedValue::new(unconsumed).drop_with(&mut worker_drop_sink(w));
    w.throw_panic(RtPanic::IndexOutOfBounds {
        index,
        length: i64::try_from(len).unwrap_or(i64::MAX),
    });
}

/// Lock-serialized append to `arr` with optimistic pre-allocation on growth:
/// NEVER allocates or triggers GC while holding `LOCKED`, publishes
/// `(new_len, ptr)` atomically via ONE 128-bit `atomic_store_u128_pub`, and
/// returns the new length computed under `LOCKED` (`NB-127`).
pub unsafe fn array_push(w: &mut OSWorker, arr: Value, val: Value) -> i64 {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        OwnedValue::new(val).drop_with(&mut worker_drop_sink(w));
        w.throw_panic(RtPanic::UserPanic("TypeError: expected array for push"));
        return 0;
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
            let v = OwnedValue::new(w.get_root(r_val)).store_into();
            let new_len = len + 1;
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                w.heap().store_slot(w.no_gc(), &*data.add(len), v);
                publish_array_len_and_storage(w, obj, new_len, st);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return i64::try_from(new_len).unwrap_or(i64::MAX);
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
            let v = OwnedValue::new(w.get_root(r_val)).store_into();
            let new_len = cur_len + 1;
            let data = unsafe { array_storage_data_ptr(cur_st.addr().as_ptr().cast::<u8>()) };
            unsafe {
                w.heap().store_slot(w.no_gc(), &*data.add(cur_len), v);
                publish_array_len_and_storage(w, obj, new_len, cur_st);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return i64::try_from(new_len).unwrap_or(i64::MAX);
        }

        if cur_len < desired_cap {
            // Install our pre-allocated storage, copy elements, and publish atomically.
            let prealloc_raw = value_as_raw_ptr(w.get_root(r_new_storage));
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            let v = OwnedValue::new(w.get_root(r_val)).store_into();
            unsafe {
                append_into_new_storage(w, obj, cur_st, cur_len, prealloc, v);
                unlock_container(obj);
            }
            w.pop_roots_to(mark);
            return i64::try_from(cur_len + 1).unwrap_or(i64::MAX);
        }

        // Another writer grew and filled beyond `desired_cap` while we allocated; retry.
        unsafe { unlock_container(obj) };
        w.pop_roots_to(r_new_storage);
    }
}

/// Copies the `len` elements of `old` into the larger `new`, appends `val`,
/// and publishes `new` as the storage of `arr`.
///
/// # Safety
/// `arr` must be locked or unreachable from other threads, and hold `len`
/// elements in `old`; `new` must have room for `len + 1`.
unsafe fn append_into_new_storage(
    w: &OSWorker,
    arr: *mut ArrayObject,
    old: ThinPtr<ArrayStorageObject>,
    len: usize,
    new: ThinPtr<ArrayStorageObject>,
    val: Value,
) {
    let no_gc = w.no_gc();
    let stored_val = OwnedValue::new(val).store_into();
    unsafe {
        let src = array_storage_data_ptr(old.addr().as_ptr().cast::<u8>());
        let dst = array_storage_data_ptr(new.addr().as_ptr().cast::<u8>());
        for i in 0..len {
            w.heap()
                .store_slot(no_gc, &*dst.add(i), (*src.add(i)).get_relaxed());
        }
        w.heap().store_slot(no_gc, &*dst.add(len), stored_val);
        publish_array_len_and_storage(w, arr, len + 1, new);
    }
}

/// [`array_push`] on an array no other thread can reach: takes no lock, and
/// releases a large storage it outgrows at once instead of at the next major
/// collection.
///
/// # Safety
/// No other thread may reach `arr`, and nothing but `arr` may refer to its
/// storage: no runtime frame may hold the storage across this call.
pub unsafe fn array_push_local(w: &mut OSWorker, arr: Value, val: Value) -> i64 {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        w.throw_panic(RtPanic::UserPanic("TypeError: expected array for push"));
        return 0;
    }
    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *(*obj).ptr.as_ref().capacity() } as usize;
    #[allow(clippy::cast_possible_truncation)]
    if unsafe { (*obj).len as usize } < cap {
        // Compiled code stores in place while there is room.
        return unsafe { array_push(w, arr, val) };
    }

    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_val = w.push_root(val);
    let new = w.alloc_array_storage(if cap == 0 { 4 } else { cap.saturating_mul(2) });
    // The allocation may collect, which moves the array and a nursery storage:
    // read both again.
    let obj = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
    let old = unsafe { (*obj).ptr };
    unsafe {
        append_into_new_storage(w, obj, old, cap, new, w.get_root(r_val));
        w.heap().free_large_object(old.addr().as_ptr() as usize);
    }
    w.pop_roots_to(mark);
    i64::try_from(cap + 1).unwrap_or(i64::MAX)
}

/// Empties `arr` and releases its large storage now instead of at the next
/// major collection. Releasing an array twice does nothing the second time.
///
/// # Safety
/// No thread may reach `arr` after this call.
pub unsafe fn array_release_local(w: &mut OSWorker, arr: Value) {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return;
    }
    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    let st = unsafe { (*obj).ptr };
    if unsafe { *st.as_ref().capacity() } < ARRAY_STORAGE_LARGE_MIN_CAPACITY as u64 {
        return;
    }
    let empty = w.sentinels().empty_array_storage;
    unsafe {
        publish_array_len_and_storage(w, obj, 0, empty);
        w.heap().free_large_object(st.addr().as_ptr() as usize);
    }
}

/// [`array_release_local`] on every array a field of the instance `holder`
/// holds.
///
/// # Safety
/// No thread may reach `holder` or anything in its fields after this call.
pub unsafe fn array_release_fields(w: &mut OSWorker, holder: Value) {
    if unsafe { value_layout(holder) } != Some(ObjectLayout::Instance) {
        return;
    }
    let raw = value_as_raw_ptr(holder);
    let Some(class) = (unsafe { instance_class_ref(holder) }) else {
        return;
    };
    let first = usize::from(*class.type_args());
    for field in first..first + usize::from(*class.field_count()) {
        let value = unsafe { (*instance_slots_ptr(raw).add(field)).get_relaxed() };
        unsafe { array_release_local(w, value) };
    }
}

/// Lock-serialized bounds-checked `ArrayObject` write returning `Err(len)` if
/// `index >= len` (never throws; applies GC card-table write barrier).
pub unsafe fn array_try_set(
    w: &mut OSWorker,
    arr: Value,
    index: usize,
    val: Value,
) -> Result<(), usize> {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return Err(0);
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_val = w.push_root(val);
    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    if index >= len {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Err(len);
    }
    let st = unsafe { (*obj).ptr };
    let v = w.get_root(r_val);
    let no_gc = w.no_gc();
    unsafe {
        let data = array_storage_data_ptr(st.addr().as_ptr().cast::<u8>());
        w.heap().store_slot(no_gc, &*data.add(index), v);
        unlock_container(obj);
    }
    w.pop_roots_to(mark);
    Ok(())
}

/// Lock-serialized atomic pop returning `Some(val)` or `None` if empty.
pub unsafe fn array_try_pop(w: &mut OSWorker, arr: Value) -> Option<Value> {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return None;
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
        return None;
    }
    let val = unsafe {
        let new_len = len - 1;
        let data = array_storage_data_ptr(st.addr().as_ptr().cast::<u8>());
        let popped = (*data.add(new_len)).get_relaxed();
        publish_array_len_and_storage(w, obj, new_len, st);
        unlock_container(obj);
        popped
    };
    w.pop_roots_to(mark);
    Some(val)
}

/// CoW-safe slice write into a `BytesObject` at `offset`. Returns `Err(len)` if
/// `offset + src.len() > len` or `bytes_val` is not a `BytesObject`.
pub unsafe fn bytes_write_at(
    w: &mut OSWorker,
    bytes_val: Value,
    offset: usize,
    src: &[u8],
) -> Result<(), usize> {
    if unsafe { value_layout(bytes_val) } != Some(ObjectLayout::Bytes) {
        return Err(0);
    }
    let mark = w.root_mark();
    let r_bytes = w.push_root(bytes_val);
    let obj = unsafe { lock_container_rooted::<BytesObject>(w, r_bytes) };
    #[allow(clippy::cast_possible_truncation)]
    let len = unsafe { (*obj).len as usize };
    let Some(end) = offset.checked_add(src.len()) else {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Err(len);
    };
    if end > len {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Err(len);
    }
    if src.is_empty() {
        unsafe { unlock_container(obj) };
        w.pop_roots_to(mark);
        return Ok(());
    }
    let mut old_arc: Option<ThinArc<[u8]>> = None;
    let obj_ref = unsafe { &*obj };
    if unsafe { obj_ref.is_unique_locked() } {
        let dst = &obj_ref.as_atomic_slice()[offset..end];
        for (cell, &b) in dst.iter().zip(src.iter()) {
            cell.store(b, Ordering::Release);
        }
    } else {
        let mut owned = copy_atomic_bytes(obj_ref.as_atomic_slice());
        owned[offset..end].copy_from_slice(src);
        let new_arc = ThinArc::<[u8]>::from(owned.as_slice());
        old_arc = unsafe { obj_ref.swap_arc_locked(new_arc) };
    }
    unsafe { unlock_container(obj) };
    w.pop_roots_to(mark);
    if let Some(old) = old_arc {
        w.heap().retire_cow_bytes(old);
        if w.heap().should_collect_for_external() {
            w.collect_minor(0);
        } else {
            w.poll_safepoint();
        }
    }
    Ok(())
}

/// Lock-serialized pop of the last element of `arr`, or `Value::NULL` if empty.
pub unsafe fn array_pop(w: &mut OSWorker, arr: Value) -> Value {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        w.throw_panic(RtPanic::UserPanic("TypeError: expected array for pop"));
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

/// Lock-serialized clear of `arr` (`len = 0`).
pub unsafe fn array_clear(w: &mut OSWorker, arr: Value) {
    unsafe { array_truncate(w, arr, 0) };
}

/// Lock-serialized cut of `arr` to at most `new_len` elements, leaving dead
/// tail slots to be cleared by Stop-The-World GC so concurrent wait-free
/// readers remain safe.
pub(crate) unsafe fn array_truncate(w: &mut OSWorker, arr: Value, new_len: usize) {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    unsafe {
        let storage = (*obj).ptr;
        #[allow(clippy::cast_possible_truncation)]
        let len = ((*obj).len as usize).min(new_len);
        publish_array_len_and_storage(w, obj, len, storage);
        unlock_container(obj);
    }
    w.pop_roots_to(mark);
}

/// Returns a new array containing elements `[start, end)` of `arr`.
pub unsafe fn array_slice(w: &mut OSWorker, arr: Value, start: i64, end: i64) -> Value {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        let unk_ty = w.sentinels().unknown_type;
        return w.alloc_array_val(0, unk_ty);
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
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

/// Fast-path array join for elements without custom `ToString` hooks; bails with
/// [`NeedsResumable`] on the first hooked element.
pub(crate) unsafe fn array_join_fast(
    w: &mut OSWorker,
    arr: Value,
    sep: Value,
) -> Result<Value, NeedsResumable> {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return Ok(w.alloc_string_val(""));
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
        match unsafe { format_value_fast(w, elem, false) } {
            Ok(part) => out.push_str(&part),
            Err(e) => {
                w.pop_roots_to(mark);
                return Err(e);
            }
        }
        i += 1;
    }

    w.pop_roots_to(mark);
    Ok(w.alloc_string_val(&out))
}

/// Joins an array's elements into a string separated by `sep` (non-hooked fast path).
pub unsafe fn array_join(w: &mut OSWorker, arr: Value, sep: Value) -> Value {
    unsafe { array_join_fast(w, arr, sep) }.unwrap_or(Value::NULL)
}

/// Returns a new array containing the elements of `arr` in reverse order.
pub unsafe fn array_reverse(w: &mut OSWorker, arr: Value) -> Value {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        let unk_ty = w.sentinels().unknown_type;
        return w.alloc_array_val(0, unk_ty);
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
    let elem_ty = unsafe { (*obj).ty };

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

/// Reverses `arr` in place in $O(n)$ with zero heap allocation.
pub unsafe fn array_reverse_in_place(w: &mut OSWorker, arr: Value) {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return;
    }
    let mark = w.root_mark();
    let r_arr = w.push_root(arr);

    let obj = unsafe { lock_container_rooted::<ArrayObject>(w, r_arr) };
    let (len, storage) = unsafe { snapshot_array_len_and_storage(obj) };
    if len > 1 {
        let no_gc = w.no_gc();
        let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
        let half = len / 2;
        for i in 0..half {
            let j = len - 1 - i;
            unsafe {
                let left = (*data.add(i)).get_relaxed();
                let right = (*data.add(j)).get_relaxed();
                w.heap().store_slot(no_gc, &*data.add(i), right);
                w.heap().store_slot(no_gc, &*data.add(j), left);
            }
        }
    }
    unsafe { unlock_container(obj) };
    w.pop_roots_to(mark);
}

/// Concatenates two arrays into a newly allocated `ArrayObject`.
pub unsafe fn array_concat(w: &mut OSWorker, a: Value, b: Value) -> Value {
    let mark = w.root_mark();
    let ra = w.push_root(a);
    let rb = w.push_root(b);

    let (len_a, elem_ty) = if unsafe { value_layout(a) } == Some(ObjectLayout::Array) {
        let obj = value_as_raw_ptr(a).cast::<ArrayObject>();
        let (l, _) = unsafe { snapshot_array_len_and_storage(obj) };
        (l, unsafe { (*obj).ty })
    } else if unsafe { value_layout(b) } == Some(ObjectLayout::Array) {
        let obj = value_as_raw_ptr(b).cast::<ArrayObject>();
        (0, unsafe { (*obj).ty })
    } else {
        (0, w.sentinels().unknown_type)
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
                        let elem = mark_borrowed_value((*src.add(i)).get_relaxed());
                        w.heap().store_slot(no_gc, &*dst.add(written), elem);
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
                        let elem = mark_borrowed_value((*src.add(i)).get_relaxed());
                        w.heap().store_slot(no_gc, &*dst.add(written), elem);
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

/// Probes a **locked** `MapObject` for `key` with precomputed non-zero `hash`.
///
/// - When `index` is `None` (small map `<= 8`), scans `hashes[0..used]` linearly and
///   returns `Ok(Ok((entry_index, None)))` if found, or `Ok(Err(None))` if absent.
/// - When `index` is `Some`, probes `MapIndexObject::slots` and returns
///   `Ok(Ok((entry_index, Some(bucket_index))))` if found, or `Ok(Err(Some(first_insert_bucket)))`.
/// - Returns `Err(NeedsResumable)` if key equality requires a custom `Equals` hook,
///   a nested `Map` comparison, or recursion deeper than [`MAX_RECURSION_DEPTH`].
#[allow(clippy::type_complexity)]
pub(crate) unsafe fn map_probe_locked(
    w: &OSWorker,
    map: *mut MapObject,
    key: Value,
    hash: u32,
) -> Result<Result<(usize, Option<usize>), Option<usize>>, NeedsResumable> {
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
                if unsafe { value_eq_no_gc(w, rec.key.get_relaxed(), key) }? {
                    return Ok(Ok((i, None)));
                }
            }
        }
        return Ok(Err(None));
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
            return Ok(Err(Some(first_tombstone.unwrap_or(bucket))));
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
                    if unsafe { value_eq_no_gc(w, rec.key.get_relaxed(), key) }? {
                        return Ok(Ok((entry_idx, Some(bucket))));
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
    NeedsResumable,
}

/// Speculative single probe attempt under an epoch seqlock read snapshot.
///
/// All loads are atomic relaxed and bounds/invariant-checked because a concurrent
/// writer may be mutating the map; the caller validates `(flags & LOCKED) == 0`
/// and `epoch1 == epoch2` after a fence before trusting the result.
unsafe fn map_probe_seqlock_attempt(
    map: *const MapObject,
    hash: u32,
    is_key: impl Fn(Value) -> Result<bool, NeedsResumable>,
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
                match is_key(entry_key) {
                    Ok(true) => return MapProbeOutcome::Found(rec.value.get_relaxed()),
                    Ok(false) => {}
                    Err(NeedsResumable) => return MapProbeOutcome::NeedsResumable,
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
                    match is_key(entry_key) {
                        Ok(true) => return MapProbeOutcome::Found(rec.value.get_relaxed()),
                        Ok(false) => {}
                        Err(NeedsResumable) => return MapProbeOutcome::NeedsResumable,
                    }
                }
            }
        }
        bucket = (bucket + 1) & mask;
    }

    MapProbeOutcome::Retry
}

/// Looks up a string key without the worker: no rooting, no allocation, and it
/// never lets the collector run, not even while it waits for a writer.
pub(crate) unsafe fn map_get_str(map: *mut MapObject, key: &str) -> Option<Value> {
    // Enough for a writer that is already active to finish.
    const LOCK_FREE_TRIES: usize = 16;

    let hash = fnv1a_32(key.as_bytes());
    let is_key = |entry: Value| Ok(unsafe { bex2_heap::read_string_str(entry) } == Some(key));
    let flags = unsafe { AtomicU8::from_ptr(map.cast::<u8>().add(1)) };
    let is_locked = || flags.load(Ordering::Acquire) & ObjectHeaderFlags::LOCKED.bits() != 0;
    for _ in 0..LOCK_FREE_TRIES {
        let before = unsafe { (*map).epoch.load(Ordering::Acquire) };
        if !is_locked() {
            let outcome = unsafe { map_probe_seqlock_attempt(map, hash, is_key) };
            fence(Ordering::SeqCst);
            let unchanged =
                !is_locked() && unsafe { (*map).epoch.load(Ordering::Relaxed) } == before;
            match outcome {
                MapProbeOutcome::Found(val) if unchanged => return Some(val),
                MapProbeOutcome::NotFound if unchanged => return None,
                _ => {}
            }
        }
        std::hint::spin_loop();
    }
    // Waiting is safe: the holder of the lock never allocates or collects.
    while !unsafe { try_lock_object(map.cast()) } {
        std::thread::yield_now();
    }
    let outcome = unsafe { map_probe_seqlock_attempt(map, hash, is_key) };
    unsafe { unlock_container(map) };
    match outcome {
        MapProbeOutcome::Found(val) => Some(val),
        MapProbeOutcome::NotFound => None,
        _ => unreachable!("a locked map is consistent, and string keys compare in place"),
    }
}

/// Returns `Some(fresh_value)` if `obj` (held under `LOCKED`) still stores the exact
/// same key value (`expected_key`) with `hash` at `entry_idx` (no rehash, delete, or
/// replacement of that slot — at most an in-place value update).
pub(crate) unsafe fn map_entry_value_if_key_unchanged(
    obj: *const MapObject,
    entry_idx: usize,
    hash: u32,
    expected_key: Value,
) -> Option<Value> {
    let entries_ptr = unsafe { (*obj).entries };
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
    let used = unsafe { (*obj).used } as usize;
    if entry_idx >= used || entry_idx >= cap {
        return None;
    }
    let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };
    let entry_hash =
        unsafe { (&*hashes.add(entry_idx).cast::<AtomicU32>()).load(Ordering::Relaxed) };
    if entry_hash != hash {
        return None;
    }
    let rec = unsafe { &*map_entries_records_ptr(entries_raw).add(entry_idx) };
    let cur_key = rec.key.get_relaxed();
    if cur_key.without_borrowed().header() == expected_key.without_borrowed().header()
        && value_raw_payload(cur_key) == value_raw_payload(expected_key)
    {
        Some(rec.value.get_relaxed())
    } else {
        None
    }
}

/// Collects hash-matching `(entry_idx, bucket_opt, key_val)` candidates and the
/// first available insert bucket while the caller holds `LOCKED` on `obj`.
/// Returns `(candidates, first_insert_bucket, saved_epoch, saved_len, saved_used)`.
#[allow(clippy::type_complexity)]
pub(crate) unsafe fn map_collect_locked_candidates(
    obj: *mut MapObject,
    hash: u32,
) -> (
    Vec<(usize, Option<usize>, Value)>,
    Option<usize>,
    u32,
    u32,
    u32,
) {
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
    let saved_epoch = unsafe { (*obj).epoch.load(Ordering::Relaxed) };
    let saved_len = unsafe { (*obj).len };
    let saved_used = unsafe { (*obj).used };
    (
        candidates,
        first_insert_bucket,
        saved_epoch,
        saved_len,
        saved_used,
    )
}

/// Speculatively collects hash-matching `(entry_idx, entry_key, entry_val)` candidates inside a
/// seqlock reader window for keys with custom `baml.ops.Equals` hooks.
unsafe fn map_collect_seqlock_candidates(
    map: *const MapObject,
    hash: u32,
    out: &mut Vec<(usize, Value, Value)>,
) -> Option<(u32, u32)> {
    out.clear();
    let len = unsafe { (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) };
    let used_u32 =
        unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Relaxed) };
    let used = used_u32 as usize;
    let (entries_ptr, index_opt) = unsafe { snapshot_map_backing(map) };
    if len == 0 {
        return Some((len, used_u32));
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
        return None;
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
                out.push((i, rec.key.get_relaxed(), rec.value.get_relaxed()));
            }
        }
        return Some((len, used_u32));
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
        return None;
    }
    let mask = slot_count - 1;
    let slots = unsafe { map_index_slots_ptr(index_raw) };
    let mut bucket = (hash as usize) & mask;
    for _ in 0..slot_count {
        let slot = unsafe { (&*slots.add(bucket).cast::<AtomicU64>()).load(Ordering::Acquire) };
        if slot == MAP_SLOT_EMPTY {
            return Some((len, used_u32));
        }
        if slot != MAP_SLOT_TOMBSTONE {
            let (slot_hash, entry_idx) = unpack_map_slot(slot);
            if slot_hash == hash {
                if entry_idx >= entries_cap {
                    return None;
                }
                let entry_hash = unsafe {
                    (&*hashes.add(entry_idx).cast::<AtomicU32>()).load(Ordering::Relaxed)
                };
                if entry_hash == hash {
                    let rec = unsafe { &*records.add(entry_idx) };
                    out.push((entry_idx, rec.key.get_relaxed(), rec.value.get_relaxed()));
                }
            }
        }
        bucket = (bucket + 1) & mask;
    }
    None
}

/// Consistent seqlock snapshot of all live `(key, value, hash)` entries in insertion order.
/// Zero atomic writes on uncontended reads; safepoint-aware backoff on writer contention.
pub(crate) unsafe fn snapshot_map_entries_rooted(
    w: &mut OSWorker,
    r_map: usize,
) -> Vec<(Value, Value, u32)> {
    let mut out = Vec::new();
    let mut spins: u32 = 0;
    loop {
        let map = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        if unsafe { MapObject::try_snapshot(map, &mut out) } {
            return out;
        }
        spins = spins.wrapping_add(1);
        if spins < 16 {
            std::hint::spin_loop();
        } else {
            w.poll_safepoint();
            std::thread::yield_now();
            spins = 0;
        }
    }
}

/// Collects a consistent seqlock snapshot of hash-matching `(entry_idx, key, val)` candidates
/// for `r_map` without holding `LOCKED`, returning `(candidates, snapshot_epoch, len, used)`.
#[allow(clippy::type_complexity)]
pub(crate) unsafe fn map_collect_seqlock_candidates_rooted(
    worker: &mut OSWorker,
    r_map: usize,
    hash: u32,
) -> (Vec<(usize, Value, Value)>, u32, u32, u32) {
    let mut candidates: Vec<(usize, Value, Value)> = Vec::new();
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
        let dims = unsafe { map_collect_seqlock_candidates(map_ptr, hash, &mut candidates) };
        fence(Ordering::SeqCst);
        let f2 = flags_atom.load(Ordering::Acquire);
        let e2 = unsafe { (*map_ptr).epoch.load(Ordering::Relaxed) };
        if let Some((len, used)) = dims
            && (f2 & ObjectHeaderFlags::LOCKED.bits()) == 0
            && e1 == e2
        {
            return (candidates, e1, len, used);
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

/// Epoch seqlock map lookup for non-hooked keys: zero atomic writes on uncontended reads,
/// safepoint-aware backoff on writer contention. Returns `Err(NeedsResumable)` if key
/// comparison requires a custom `Equals` hook, nested `Map` comparison, or deep recursion.
pub(crate) unsafe fn map_lookup_seqlock_fast(
    worker: &mut OSWorker,
    r_map: usize,
    r_key: usize,
    hash: u32,
) -> Result<Option<Value>, NeedsResumable> {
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
        let is_key = |entry| unsafe { value_eq_no_gc(worker, entry, key) };
        let attempt = unsafe { map_probe_seqlock_attempt(map_ptr, hash, is_key) };
        // Full fence ensures speculative reads complete before checking LOCKED and epoch.
        fence(Ordering::SeqCst);
        let f2 = flags_atom.load(Ordering::Acquire);
        let e2 = unsafe { (*map_ptr).epoch.load(Ordering::Relaxed) };
        if (f2 & ObjectHeaderFlags::LOCKED.bits()) == 0 && e1 == e2 {
            match attempt {
                MapProbeOutcome::Found(val) => return Ok(Some(val)),
                MapProbeOutcome::NotFound => return Ok(None),
                MapProbeOutcome::NeedsResumable => return Err(NeedsResumable),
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

/// Fast-path `map_has`; bails with [`NeedsResumable`] when `key` needs custom `Hash` or `Equals`.
pub(crate) unsafe fn map_has_fast(
    w: &mut OSWorker,
    map: Value,
    key: Value,
) -> Result<bool, NeedsResumable> {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return Ok(false);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
        Err(FastHashErr::Unhashable(err)) => {
            w.pop_roots_to(mark);
            if !w.has_exception() {
                w.throw_panic(RtPanic::UserPanic(&err));
            }
            return Ok(false);
        }
    };
    let found = unsafe { map_lookup_seqlock_fast(w, r_map, r_key, hash) };
    w.pop_roots_to(mark);
    found.map(|opt| opt.is_some())
}

/// Executes a synchronous map operation: runs `fast`, falling back to `MapOpDriver`
/// for hook-free deep/DAG/nested-map keys, or raising a BAML panic on an actual hook
/// (while preserving any already-pending exception on `w`).
#[inline]
fn run_sync_map_op(
    w: &mut OSWorker,
    kind: crate::resumable::MapOpKind,
    map: Value,
    key: Value,
    val: Value,
    fast: impl FnOnce(&mut OSWorker, Value, Value, Value) -> Result<Value, NeedsResumable>,
) -> Value {
    use crate::resumable::{MapOpKind, SyncMapHookKind};
    let (op, default_ret) = match kind {
        MapOpKind::Has => ("map_has", Value::boolean(false)),
        MapOpKind::GetOrNull => ("map_get_or_null", Value::NULL),
        MapOpKind::GetOpt => ("map_get_opt", Value::OMITTED),
        MapOpKind::Get => ("map_get", Value::NULL),
        MapOpKind::SetReturningPrev => ("map_set", Value::NULL),
        MapOpKind::ReplaceExisting => ("map_replace_existing", Value::NULL),
        MapOpKind::Remove => ("map_remove", Value::NULL),
        MapOpKind::RemoveOpt => ("map_try_remove", Value::OMITTED),
        MapOpKind::GetOrInsert => ("map_get_or_insert", Value::NULL),
    };
    let mark = w.root_mark();
    let (r_map, r_key, r_val) = (w.push_root(map), w.push_root(key), w.push_root(val));
    let res = match fast(w, map, key, val) {
        Ok(v) => v,
        Err(NeedsResumable) if w.has_exception() => default_ret,
        Err(NeedsResumable) => match crate::resumable::map_op_sync_fallback(
            w,
            kind,
            w.get_root(r_map),
            w.get_root(r_key),
            w.get_root(r_val),
        ) {
            Ok(v) => v,
            Err(hook_kind) => {
                if !w.has_exception() {
                    let msg = match hook_kind {
                        SyncMapHookKind::HashOrEq => format!(
                            "map key requires custom Hash/Equals hook, which is unsupported in synchronous {op}"
                        ),
                        SyncMapHookKind::ToString => format!(
                            "missing map key requires custom ToString hook, which is unsupported in synchronous {op}"
                        ),
                    };
                    w.throw_panic(RtPanic::UserPanic(&msg));
                }
                default_ret
            }
        },
    };
    w.pop_roots_to(mark);
    res
}

/// Returns `true` if `map` contains `key` (non-hooked sync path).
pub unsafe fn map_has(w: &mut OSWorker, map: Value, key: Value) -> bool {
    run_sync_map_op(
        w,
        crate::resumable::MapOpKind::Has,
        map,
        key,
        Value::NULL,
        |w, m, k, _| unsafe { map_has_fast(w, m, k) }.map(Value::boolean),
    )
    .as_boolean()
    .unwrap_or(false)
}

/// Fast-path `map_get_or_null`; bails with [`NeedsResumable`] when `key` needs custom `Hash` or `Equals`.
pub(crate) unsafe fn map_get_or_null_fast(
    w: &mut OSWorker,
    map: Value,
    key: Value,
) -> Result<Value, NeedsResumable> {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return Ok(Value::NULL);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
        Err(FastHashErr::Unhashable(err)) => {
            w.pop_roots_to(mark);
            if !w.has_exception() {
                w.throw_panic(RtPanic::UserPanic(&err));
            }
            return Ok(Value::NULL);
        }
    };
    let res = unsafe { map_lookup_seqlock_fast(w, r_map, r_key, hash) };
    w.pop_roots_to(mark);
    res.map(|opt| opt.unwrap_or(Value::NULL))
}

/// Looks up `key` in `map`, returning `Value::NULL` if absent (non-hooked sync path).
pub unsafe fn map_get_or_null(w: &mut OSWorker, map: Value, key: Value) -> Value {
    run_sync_map_op(
        w,
        crate::resumable::MapOpKind::GetOrNull,
        map,
        key,
        Value::NULL,
        |w, m, k, _| unsafe { map_get_or_null_fast(w, m, k) },
    )
}

/// Fast-path `map_get`; bails with [`NeedsResumable`] if hashing, equality, or missing-key
/// formatting requires a custom BAML hook.
pub(crate) unsafe fn map_get_fast(
    w: &mut OSWorker,
    map: Value,
    key: Value,
) -> Result<Value, NeedsResumable> {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        w.throw_panic(RtPanic::UserPanic("TypeError: expected map"));
        return Ok(Value::NULL);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
        Err(FastHashErr::Unhashable(err)) => {
            w.pop_roots_to(mark);
            if !w.has_exception() {
                w.throw_panic(RtPanic::UserPanic(&err));
            }
            return Ok(Value::NULL);
        }
    };
    match unsafe { map_lookup_seqlock_fast(w, r_map, r_key, hash) } {
        Ok(Some(found)) => {
            w.pop_roots_to(mark);
            return Ok(found);
        }
        Ok(None) => {}
        Err(NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
    }
    let cur_key = w.get_root(r_key);
    w.pop_roots_to(mark);
    let k_str = unsafe { format_value_fast(w, cur_key, false) }?;
    w.throw_panic(RtPanic::MapKeyNotFound { key: &k_str });
    Ok(Value::NULL)
}

/// Looks up `key` in `map` via seqlock; throws an exception if absent, unhashable,
/// or if `key` requires custom `Hash` / `Equals` / `ToString` hooks.
pub unsafe fn map_get(w: &mut OSWorker, map: Value, key: Value) -> Value {
    run_sync_map_op(
        w,
        crate::resumable::MapOpKind::Get,
        map,
        key,
        Value::NULL,
        |w, m, k, _| unsafe { map_get_fast(w, m, k) },
    )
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

/// Returns the backing entries capacity of a locked `MapObject`.
#[inline]
pub(crate) unsafe fn map_capacity_locked(obj: *const MapObject) -> usize {
    #[allow(clippy::cast_possible_truncation)]
    {
        unsafe { *(*obj).entries.as_ref().capacity() as usize }
    }
}

/// Unlocks empty `obj`, allocates initial `cap = 4` backing outside the lock,
/// re-locks `r_map`, and installs it if still empty.
pub(crate) unsafe fn map_init_empty_locked(w: &mut OSWorker, r_map: usize, obj: *mut MapObject) {
    unsafe { unlock_container(obj) };
    let init_cap = 4usize;
    let new_entries = w.alloc_map_entries(init_cap);
    let r_entries =
        w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_entries.cast::<Object>()) });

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
}

/// Unlocks `obj`, pre-allocates rehashed backing for `next_cap`, re-locks `r_map`,
/// and installs it if still needed. Returns `false` if `next_cap` exceeds `i32::MAX`
/// (with `RtPanic::AllocFailure` thrown).
pub(crate) unsafe fn map_rehash_locked(
    w: &mut OSWorker,
    r_map: usize,
    obj: *mut MapObject,
    next_cap: usize,
) -> bool {
    unsafe { unlock_container(obj) };
    if next_cap > (i32::MAX as usize) {
        w.throw_panic(RtPanic::AllocFailure(
            "MapCapacityExceeded: map exceeds maximum entry count",
        ));
        return false;
    }

    let new_entries = w.alloc_map_entries(next_cap);
    let r_entries =
        w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_entries.cast::<Object>()) });
    let r_index = if next_cap > SMALL_MAP_MAX_CAP {
        let new_index = w.alloc_map_index((next_cap * 2).next_power_of_two());
        Some(w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_index.cast::<Object>()) }))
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
            ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(ne_raw.cast()))
        };
        let ni = r_index.map(|ri| {
            let ni_raw = value_as_raw_ptr(w.get_root(ri));
            unsafe { ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(ni_raw.cast())) }
        });
        unsafe {
            map_install_rehashed_locked(w, obj, ne, ni, next_cap);
            unlock_map_bump_version(obj);
        }
    } else {
        unsafe { unlock_container(obj) };
    }
    w.pop_roots_to(r_entries);
    true
}

/// Inserts a new `(key, val, hash)` entry into locked `obj` at `bucket_opt`.
/// Always unlocks `obj`. Returns `Ok(())` on success, `Err(Some(next_cap))` when a
/// rehash is required first, or `Err(None)` on capacity overflow panic.
pub(crate) unsafe fn map_insert_new_locked(
    w: &mut OSWorker,
    obj: *mut MapObject,
    cur_key: Value,
    cur_val: Value,
    hash: u32,
    bucket_opt: Option<usize>,
) -> Result<(), Option<usize>> {
    unsafe { map_insert_new_locked_inner(w, obj, cur_key, cur_val, hash, bucket_opt, false) }
}

#[allow(clippy::too_many_arguments)]
unsafe fn map_insert_new_locked_inner(
    w: &mut OSWorker,
    obj: *mut MapObject,
    cur_key: Value,
    cur_val: Value,
    hash: u32,
    bucket_opt: Option<usize>,
    preserve_borrowed: bool,
) -> Result<(), Option<usize>> {
    let entries_ptr = unsafe { (*obj).entries };
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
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
        return Err(Some(next_cap));
    }

    let Ok(used_u32) = u32::try_from(used) else {
        unsafe { unlock_container(obj) };
        w.throw_panic(RtPanic::AllocFailure(
            "MapCapacityExceeded: map entry index exceeds u32",
        ));
        return Err(None);
    };
    let key_owned = OwnedValue::new(cur_key);
    let val_owned = OwnedValue::new(cur_val);
    let stored_val = if preserve_borrowed {
        val_owned.into_return()
    } else {
        val_owned.store_into()
    };
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    let no_gc = w.no_gc();
    unsafe {
        let rec = &*map_entries_records_ptr(entries_raw).add(used);
        let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
        w.heap().store_slot(no_gc, &rec.key, key_owned.store_into());
        w.heap().store_slot(no_gc, &rec.value, stored_val);
        (&*hashes.add(used).cast::<AtomicU32>()).store(hash, Ordering::Release);
        if let (Some(idx_ptr), Some(bucket)) = (index_opt, bucket_opt) {
            fence(Ordering::Release);
            let slots = map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>());
            (&*slots.add(bucket).cast::<AtomicU64>())
                .store(pack_map_slot(hash, used_u32), Ordering::Release);
        }
        (&*(&raw const (*obj).used).cast::<AtomicU32>()).store(used_u32 + 1, Ordering::Release);
        #[allow(clippy::cast_possible_truncation)]
        (&*(&raw const (*obj).len).cast::<AtomicU32>()).store((live + 1) as u32, Ordering::Release);
        unlock_map_bump_version(obj);
    }
    Ok(())
}

/// Whether BAML code decides the hash of the enum variant `val`.
pub(crate) fn has_custom_hash(w: &OSWorker, val: Value) -> bool {
    lookup_structural_iface(w, HookKind::Hash).is_some_and(|(iface, method)| {
        // SAFETY: `val` is live, and so are interface declarations.
        unsafe { resolve_custom_interface_method(w, val, Some(iface), method).is_some() }
    })
}

/// The hash [`hash_value_fast`] gives a key that JSON can spell.
pub(crate) fn hash_json_key(val: Value) -> u32 {
    if val.is_null() {
        return fold_hash_u32(0x517c_c1b7_2722_0a95);
    }
    if let Some(b) = val.as_boolean() {
        return fold_hash_u32(if b {
            0x9e37_79b9_7f4a_7c15
        } else {
            0xbf58_476d_1ce4_e5b9
        });
    }
    if let Some(i) = val.as_int() {
        return fold_hash_u32(splitmix64(i.cast_unsigned()));
    }
    if let Some(f) = val.as_float() {
        let canonical = if f == 0.0 {
            0.0f64.to_bits()
        } else if f.is_nan() {
            f64::NAN.to_bits()
        } else {
            f.to_bits()
        };
        return fold_hash_u32(splitmix64(canonical));
    }
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => unsafe {
            string_hash_u32(val)
        },
        Some(ObjectLayout::EnumVariant) => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            let disc = u64::from(unsafe { (*ev).index });
            let tag_raw = unsafe { (*ev).type_tag.raw() };
            let owner_hash = if tag_raw != 0 {
                tag_raw
            } else {
                let owner_name = unsafe { (*ev).owner.as_ref().name() };
                u64::from(fnv1a_32(owner_name.as_bytes()))
            };
            fold_hash_u32(splitmix64(disc ^ owner_hash.rotate_left(17)))
        }
        Some(ObjectLayout::BigInt) => {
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
            fold_hash_u32(acc)
        }
        _ => 1,
    }
}

/// Whether two keys that JSON can spell are the same key.
pub(crate) fn eq_json_key(a: Value, b: Value) -> bool {
    if a.without_borrowed().to_words() == b.without_borrowed().to_words() {
        return true;
    }
    if let (Some(sa), Some(sb)) = (unsafe { read_str(a) }, unsafe { read_str(b) }) {
        return sa == sb;
    }
    let is_bigint = |v| unsafe { value_layout(v) } == Some(ObjectLayout::BigInt);
    is_bigint(a)
        && is_bigint(b)
        && unsafe { bigint_canonical_limbs(a, &mut [0]) == bigint_canonical_limbs(b, &mut [0]) }
}

/// Sets a key that JSON can spell (a scalar or an enum variant) in the map in
/// root `r_map`, and returns whether the map had it. Links neither
/// `hash_value_depth_fast` nor `value_eq_core`.
pub(crate) unsafe fn map_set_decoded(
    w: &mut OSWorker,
    r_map: usize,
    key: Value,
    val: Value,
) -> bool {
    let mark = w.root_mark();
    let r_k = w.push_root(key);
    let r_v = w.push_root(val);
    let hash = hash_json_key(key);
    let mut replaced = false;
    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        let cur_k = w.get_root(r_k);
        let cur_v = w.get_root(r_v);
        let entries_ptr = unsafe { (*obj).entries };
        let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
        let used = unsafe { (*obj).used } as usize;
        let records = unsafe { map_entries_records_ptr(entries_raw) };
        let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };

        let probe_res = if let Some(idx_ptr) = unsafe { (*obj).index } {
            let mask = unsafe { (*obj).mask } as usize;
            let slots = unsafe { map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>()) };
            let mut bucket = (hash as usize) & mask;
            let mut first_tombstone = None;
            let mut found = None;
            loop {
                let slot =
                    unsafe { (&*slots.add(bucket).cast::<AtomicU64>()).load(Ordering::Acquire) };
                if slot == 0 {
                    break;
                }
                if slot == MAP_SLOT_TOMBSTONE {
                    if first_tombstone.is_none() {
                        first_tombstone = Some(bucket);
                    }
                } else if (slot & 0xFFFF_FFFF) == u64::from(hash) {
                    #[allow(clippy::cast_possible_truncation)]
                    let rec_idx = ((slot >> 32) - 1) as usize;
                    let rec_key = unsafe { (*records.add(rec_idx)).key.get_relaxed() };
                    if eq_json_key(rec_key, cur_k) {
                        found = Some((rec_idx, Some(bucket)));
                        break;
                    }
                }
                bucket = (bucket + 1) & mask;
            }
            match found {
                Some(hit) => Ok(hit),
                None => Err(Some(first_tombstone.unwrap_or(bucket))),
            }
        } else {
            let mut found = None;
            for i in 0..used {
                let h = unsafe { *hashes.add(i) };
                if h == hash {
                    let rec_key = unsafe { (*records.add(i)).key.get_relaxed() };
                    if eq_json_key(rec_key, cur_k) {
                        found = Some((i, None));
                        break;
                    }
                }
            }
            match found {
                Some(hit) => Ok(hit),
                None => Err(None),
            }
        };

        match unsafe { map_finish_set_locked(w, obj, cur_k, cur_v, hash, probe_res) } {
            Ok(prev) => {
                replaced = probe_res.is_ok();
                if replaced {
                    OwnedValue::new(prev).drop_with(&mut worker_drop_sink(w));
                }
                break;
            }
            Err(Some(next_cap)) => {
                if !unsafe { map_rehash_locked(w, r_map, obj, next_cap) } {
                    let k = OwnedValue::new(w.get_root(r_k));
                    let v = OwnedValue::new(w.get_root(r_v));
                    let mut sink = worker_drop_sink(w);
                    k.drop_with(&mut sink);
                    v.drop_with(&mut sink);
                    break;
                }
            }
            Err(None) => {
                unsafe { unlock_container(obj) };
                let k = OwnedValue::new(w.get_root(r_k));
                let v = OwnedValue::new(w.get_root(r_v));
                let mut sink = worker_drop_sink(w);
                k.drop_with(&mut sink);
                v.drop_with(&mut sink);
                break;
            }
        }
    }
    w.pop_roots_to(mark);
    replaced
}

/// Applies a `set` (`NB-34`: returning the previous `Value` or `Value::NULL`) on locked `obj`.
///
/// When replacing an existing key, the unused incoming key is queued on the worker's
/// GC-rooted `DropSink` via [`OwnedValue::drop_with`] and the replaced value is returned
/// directly with zero tuple allocation.
///
/// Returns `Ok(prev)`, `Err(Some(next_cap))` when caller should call `map_rehash_locked` and
/// retry, or `Err(None)` on panic. Always unlocks `obj` on `Ok` or `Err(None)` (caller passes
/// `obj` directly to `map_rehash_locked` on `Err(Some(next_cap))`).
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn map_finish_set_locked(
    w: &mut OSWorker,
    obj: *mut MapObject,
    cur_key: Value,
    cur_val: Value,
    hash: u32,
    probe_res: Result<(usize, Option<usize>), Option<usize>>,
) -> Result<Value, Option<usize>> {
    unsafe { map_finish_set_locked_inner(w, obj, cur_key, cur_val, hash, probe_res, false) }
}

#[allow(clippy::too_many_arguments)]
unsafe fn map_finish_set_locked_inner(
    w: &mut OSWorker,
    obj: *mut MapObject,
    cur_key: Value,
    cur_val: Value,
    hash: u32,
    probe_res: Result<(usize, Option<usize>), Option<usize>>,
    preserve_borrowed: bool,
) -> Result<Value, Option<usize>> {
    match probe_res {
        Ok((existing_idx, _bucket)) => {
            let discarded_key = OwnedValue::new(cur_key);
            let new_val = OwnedValue::new(cur_val);
            let stored_val = if preserve_borrowed {
                new_val.into_return()
            } else {
                new_val.store_into()
            };
            let entries_raw = unsafe { (*obj).entries }.addr().as_ptr().cast::<u8>();
            let old_val = unsafe {
                let rec = &*map_entries_records_ptr(entries_raw).add(existing_idx);
                let old = OwnedValue::new(rec.value.get_relaxed());
                w.heap().store_slot(w.no_gc(), &rec.value, stored_val);
                unlock_map_bump_version(obj);
                old
            };
            discarded_key.drop_with(&mut worker_drop_sink(w));
            Ok(old_val.into_return())
        }
        Err(bucket_opt) => {
            unsafe {
                map_insert_new_locked_inner(
                    w,
                    obj,
                    cur_key,
                    cur_val,
                    hash,
                    bucket_opt,
                    preserve_borrowed,
                )?;
            }
            Ok(Value::NULL)
        }
    }
}

/// Replaces the value of an ALREADY-EXISTING entry on locked `obj` without taking
/// ownership of or queueing `key` onto `worker_drop_sink`. Always unlocks `obj`.
///
/// Returns `Ok(old_val)` when the entry exists, or `Err(())` if concurrently removed.
#[allow(clippy::result_unit_err)]
pub(crate) unsafe fn map_finish_replace_existing_locked(
    w: &mut OSWorker,
    obj: *mut MapObject,
    cur_val: Value,
    probe_res: Result<(usize, Option<usize>), Option<usize>>,
) -> Result<Value, ()> {
    match probe_res {
        Ok((existing_idx, _bucket)) => {
            let new_val = OwnedValue::new(cur_val);
            let entries_raw = unsafe { (*obj).entries }.addr().as_ptr().cast::<u8>();
            let old_val = unsafe {
                let rec = &*map_entries_records_ptr(entries_raw).add(existing_idx);
                let old = OwnedValue::new(rec.value.get_relaxed());
                w.heap()
                    .store_slot(w.no_gc(), &rec.value, new_val.store_into());
                unlock_map_bump_version(obj);
                old
            };
            Ok(old_val.into_return())
        }
        Err(_) => {
            unsafe { unlock_container(obj) };
            Err(())
        }
    }
}

/// Removes the probed entry on locked `obj`, pushing the removed key onto the worker's
/// GC-rooted `DropSink` via [`OwnedValue::drop_with`] and returning the old value directly
/// (or `Value::NULL` on miss) with zero tuple allocation. Always unlocks `obj`.
pub(crate) unsafe fn map_finish_remove_locked(
    w: &mut OSWorker,
    obj: *mut MapObject,
    probe_res: Result<(usize, Option<usize>), Option<usize>>,
) -> Value {
    match probe_res {
        Ok((entry_idx, bucket_opt)) => unsafe {
            let entries_ptr = (*obj).entries;
            let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let cap = *entries_ptr.as_ref().capacity() as usize;
            let rec = &*map_entries_records_ptr(entries_raw).add(entry_idx);
            let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
            let removed_key = OwnedValue::new(rec.key.get_relaxed());
            let old_val = OwnedValue::new(rec.value.get_relaxed());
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
            removed_key.drop_with(&mut worker_drop_sink(w));
            old_val.into_return()
        },
        Err(_) => {
            unsafe { unlock_container(obj) };
            Value::NULL
        }
    }
}

/// Applies `get_or_insert` on locked `obj`. When the key is already present, queues both
/// the discarded incoming key and discarded default onto the worker's `DropSink`. Same
/// unlock contract as [`map_finish_set_locked`].
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn map_finish_get_or_insert_locked(
    w: &mut OSWorker,
    obj: *mut MapObject,
    cur_key: Value,
    cur_default: Value,
    hash: u32,
    probe_res: Result<(usize, Option<usize>), Option<usize>>,
) -> Result<Value, Option<usize>> {
    match probe_res {
        Ok((existing_idx, _bucket)) => {
            let discarded_key = OwnedValue::new(cur_key);
            let discarded_default = OwnedValue::new(cur_default);
            let entries_raw = unsafe { (*obj).entries }.addr().as_ptr().cast::<u8>();
            let existing = unsafe {
                let rec = &*map_entries_records_ptr(entries_raw).add(existing_idx);
                let v = rec.value.get_relaxed();
                unlock_container(obj);
                v
            };
            let mut sink = worker_drop_sink(w);
            discarded_key.drop_with(&mut sink);
            discarded_default.drop_with(&mut sink);
            Ok(existing)
        }
        Err(bucket_opt) => {
            unsafe { map_insert_new_locked(w, obj, cur_key, cur_default, hash, bucket_opt)? };
            Ok(cur_default.without_borrowed())
        }
    }
}

/// Inserts a known-unique `(key, val)` with precomputed non-zero `hash` into `r_map`
/// without invoking any BAML hooks (used by `deep_copy` for `MapObject`).
unsafe fn map_insert_unique_with_hash(
    w: &mut OSWorker,
    r_map: usize,
    r_key: usize,
    r_val: usize,
    hash: u32,
) {
    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *(*obj).entries.as_ref().capacity() } as usize;
        if cap == 0 {
            unsafe { map_init_empty_locked(w, r_map, obj) };
            continue;
        }
        let bucket_opt = unsafe { (*obj).index }.map(|idx_ptr| {
            let idx_raw = idx_ptr.addr().as_ptr().cast::<u8>();
            #[allow(clippy::cast_possible_truncation)]
            let slot_count = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
            let mask = slot_count - 1;
            let slots = unsafe { map_index_slots_ptr(idx_raw) };
            let mut b = (hash as usize) & mask;
            while unsafe { *slots.add(b) } != MAP_SLOT_EMPTY {
                b = (b + 1) & mask;
            }
            b
        });
        let cur_k = w.get_root(r_key);
        let cur_v = w.get_root(r_val);
        match unsafe { map_insert_new_locked(w, obj, cur_k, cur_v, hash, bucket_opt) } {
            Ok(()) | Err(None) => return,
            Err(Some(next_cap)) => {
                if !unsafe { map_rehash_locked(w, r_map, obj, next_cap) } {
                    return;
                }
            }
        }
    }
}

/// Fast-path `map_set` returning the previous `Value` (or `Value::NULL`, `NB-34`).
/// Bails with [`NeedsResumable`] when `key` needs custom `Hash` or `Equals`.
pub(crate) unsafe fn map_set_fast(
    w: &mut OSWorker,
    map: Value,
    key: Value,
    val: Value,
) -> Result<Value, NeedsResumable> {
    unsafe { map_set_fast_inner(w, map, key, val, false) }
}

unsafe fn map_set_fast_inner(
    w: &mut OSWorker,
    map: Value,
    key: Value,
    val: Value,
    preserve_borrowed: bool,
) -> Result<Value, NeedsResumable> {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        let mut sink = worker_drop_sink(w);
        OwnedValue::new(key).drop_with(&mut sink);
        OwnedValue::new(val).drop_with(&mut sink);
        w.throw_panic(RtPanic::UserPanic("TypeError: expected map for set"));
        return Ok(Value::NULL);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let r_val = w.push_root(val);

    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
        Err(FastHashErr::Unhashable(err)) => {
            let k = OwnedValue::new(w.get_root(r_key));
            let v = OwnedValue::new(w.get_root(r_val));
            w.pop_roots_to(mark);
            {
                let mut sink = worker_drop_sink(w);
                k.drop_with(&mut sink);
                v.drop_with(&mut sink);
            }
            if !w.has_exception() {
                w.throw_panic(RtPanic::UserPanic(&err));
            }
            return Ok(Value::NULL);
        }
    };
    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *(*obj).entries.as_ref().capacity() } as usize;
        if cap == 0 {
            unsafe { map_init_empty_locked(w, r_map, obj) };
            continue;
        }
        let cur_key = w.get_root(r_key);
        let probe_res = match unsafe { map_probe_locked(w, obj, cur_key, hash) } {
            Ok(res) => res,
            Err(NeedsResumable) => {
                unsafe { unlock_container(obj) };
                w.pop_roots_to(mark);
                return Err(NeedsResumable);
            }
        };
        let cur_val = w.get_root(r_val);
        match unsafe {
            map_finish_set_locked_inner(
                w,
                obj,
                cur_key,
                cur_val,
                hash,
                probe_res,
                preserve_borrowed,
            )
        } {
            Ok(prev) => {
                w.pop_roots_to(mark);
                return Ok(prev);
            }
            Err(Some(next_cap)) => {
                if !unsafe { map_rehash_locked(w, r_map, obj, next_cap) } {
                    let k = OwnedValue::new(w.get_root(r_key));
                    let v = OwnedValue::new(w.get_root(r_val));
                    w.pop_roots_to(mark);
                    let mut sink = worker_drop_sink(w);
                    k.drop_with(&mut sink);
                    v.drop_with(&mut sink);
                    return Ok(Value::NULL);
                }
            }
            Err(None) => {
                let k = OwnedValue::new(w.get_root(r_key));
                let v = OwnedValue::new(w.get_root(r_val));
                w.pop_roots_to(mark);
                let mut sink = worker_drop_sink(w);
                k.drop_with(&mut sink);
                v.drop_with(&mut sink);
                return Ok(Value::NULL);
            }
        }
    }
}

/// Inserts or updates `(key, val)` in `map` while preserving insertion order (non-hooked sync path).
pub unsafe fn map_set(w: &mut OSWorker, map: Value, key: Value, val: Value) {
    if val.is_omitted() {
        OwnedValue::new(key).drop_with(&mut worker_drop_sink(w));
        w.throw_panic(RtPanic::UserPanic(
            "TypeError: cannot store omitted sentinel in map",
        ));
        return;
    }
    let prev = run_sync_map_op(
        w,
        crate::resumable::MapOpKind::SetReturningPrev,
        map,
        key,
        val,
        |w, m, k, v| unsafe { map_set_fast(w, m, k, v) },
    );
    OwnedValue::new(prev).drop_with(&mut worker_drop_sink(w));
}

/// Inserts `(key, val)` into `map` while preserving any `BORROWED` flag bit on `val`
/// (used by `reflect.Package.globals()` so dropping the returned map never drops live globals).
pub(crate) unsafe fn map_set_preserve_borrowed(
    w: &mut OSWorker,
    map: Value,
    key: Value,
    val: Value,
) {
    if let Ok(prev) = unsafe { map_set_fast_inner(w, map, key, val, true) } {
        OwnedValue::new(prev).drop_with(&mut worker_drop_sink(w));
    }
}

pub(crate) unsafe fn map_replace_existing_fast(
    w: &mut OSWorker,
    map: Value,
    borrowed_key: Value,
    new_val: Value,
) -> Result<Value, NeedsResumable> {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        OwnedValue::new(new_val).drop_with(&mut worker_drop_sink(w));
        w.throw_panic(RtPanic::UserPanic("TypeError: expected map"));
        return Ok(Value::NULL);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(borrowed_key);
    let r_val = w.push_root(new_val);

    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
        Err(FastHashErr::Unhashable(err)) => {
            let v = OwnedValue::new(w.get_root(r_val));
            w.pop_roots_to(mark);
            v.drop_with(&mut worker_drop_sink(w));
            if !w.has_exception() {
                w.throw_panic(RtPanic::UserPanic(&err));
            }
            return Ok(Value::NULL);
        }
    };

    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    let entries_ptr = unsafe { (*obj).entries };
    if unsafe { (*obj).len } == 0 || unsafe { *entries_ptr.as_ref().capacity() } == 0 {
        unsafe { unlock_container(obj) };
    } else {
        let probe_res = match unsafe { map_probe_locked(w, obj, w.get_root(r_key), hash) } {
            Ok(res) => res,
            Err(NeedsResumable) => {
                unsafe { unlock_container(obj) };
                w.pop_roots_to(mark);
                return Err(NeedsResumable);
            }
        };
        let cur_val = w.get_root(r_val);
        if let Ok(old_val) =
            unsafe { map_finish_replace_existing_locked(w, obj, cur_val, probe_res) }
        {
            w.pop_roots_to(mark);
            return Ok(old_val);
        }
    }

    let cur_key = w.get_root(r_key);
    let cur_val = w.get_root(r_val);
    let k_str = match unsafe { format_value_fast(w, cur_key, false) } {
        Ok(s) => s,
        Err(NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
    };
    w.pop_roots_to(mark);
    OwnedValue::new(cur_val).drop_with(&mut worker_drop_sink(w));
    w.throw_panic(RtPanic::MapKeyNotFound { key: &k_str });
    Ok(Value::NULL)
}

/// Replaces the value of an existing key in `map` in-place without taking ownership of
/// or queueing `borrowed_key` onto `worker_drop_sink`. Returns the old value without
/// dropping it (for `SlotRefStore` and `prepare_named_call`). Panics `MapKeyNotFound`
/// (and drops `new_val`) if the key is missing or was concurrently removed.
pub unsafe fn map_replace_existing(
    w: &mut OSWorker,
    map: Value,
    borrowed_key: Value,
    new_val: Value,
) -> Value {
    run_sync_map_op(
        w,
        crate::resumable::MapOpKind::ReplaceExisting,
        map,
        borrowed_key,
        new_val,
        |w, m, k, v| unsafe { map_replace_existing_fast(w, m, k, v) },
    )
}

/// Fast-path `map_remove`; bails with [`NeedsResumable`] when `key` needs custom `Hash` or `Equals`.
pub(crate) unsafe fn map_remove_fast(
    w: &mut OSWorker,
    map: Value,
    key: Value,
) -> Result<Value, NeedsResumable> {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        w.throw_panic(RtPanic::UserPanic("TypeError: expected map for remove"));
        return Ok(Value::NULL);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
        Err(FastHashErr::Unhashable(err)) => {
            w.pop_roots_to(mark);
            if !w.has_exception() {
                w.throw_panic(RtPanic::UserPanic(&err));
            }
            return Ok(Value::NULL);
        }
    };

    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    let entries_ptr = unsafe { (*obj).entries };
    let removed = if unsafe { (*obj).len } == 0 || unsafe { *entries_ptr.as_ref().capacity() } == 0
    {
        unsafe { unlock_container(obj) };
        Value::NULL
    } else {
        let probe_res = match unsafe { map_probe_locked(w, obj, w.get_root(r_key), hash) } {
            Ok(res) => res,
            Err(NeedsResumable) => {
                unsafe { unlock_container(obj) };
                w.pop_roots_to(mark);
                return Err(NeedsResumable);
            }
        };
        unsafe { map_finish_remove_locked(w, obj, probe_res) }
    };
    w.pop_roots_to(mark);
    Ok(removed)
}

/// Fallback for `map_get_opt` / `map_try_remove` when hashing or equality needs
/// the resumable driver (e.g. distinct hook-free nested maps/arrays/DAGs).
fn run_sync_map_opt_fallback(
    w: &mut OSWorker,
    kind: crate::resumable::MapOpKind,
    map: Value,
    key: Value,
) -> Result<Option<Value>, String> {
    if w.has_exception() {
        return Err("cannot run map operation while an exception is pending".to_string());
    }
    match crate::resumable::map_op_sync_fallback(w, kind, map, key, Value::NULL) {
        Ok(v) => {
            if let Some((exc, _ctx)) = w.take_exception() {
                let msg = unsafe { format_value_to_string(w, exc) }
                    .unwrap_or_else(|| "map operation failed".to_string());
                return Err(msg);
            }
            Ok((!v.is_omitted()).then_some(v))
        }
        Err(_) => Err("map key requires custom Hash/Equals hook".to_string()),
    }
}

/// Atomic map lookup distinguishing absent (`Ok(None)`) from present `null`
/// (`Ok(Some(Value::NULL))`). Falls back to the sync map driver for hook-free
/// structural keys (e.g. distinct nested maps/arrays), and returns `Err` if the
/// key is unhashable or requires custom `Hash`/`Equals` hooks.
pub unsafe fn map_get_opt(
    w: &mut OSWorker,
    map: Value,
    key: Value,
) -> Result<Option<Value>, String> {
    if w.has_exception() {
        return Err("cannot run map operation while an exception is pending".to_string());
    }
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return Err("expected map".to_string());
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            let m = w.get_root(r_map);
            let k = w.get_root(r_key);
            w.pop_roots_to(mark);
            return run_sync_map_opt_fallback(w, crate::resumable::MapOpKind::GetOpt, m, k);
        }
        Err(FastHashErr::Unhashable(err)) => {
            w.pop_roots_to(mark);
            return Err(err);
        }
    };
    let res = unsafe { map_lookup_seqlock_fast(w, r_map, r_key, hash) };
    let (m, k) = (w.get_root(r_map), w.get_root(r_key));
    w.pop_roots_to(mark);
    match res {
        Ok(found) => Ok(found),
        Err(NeedsResumable) => {
            run_sync_map_opt_fallback(w, crate::resumable::MapOpKind::GetOpt, m, k)
        }
    }
}

/// Atomic single-lock map removal distinguishing absent (`Ok(None)`) from
/// present `null` (`Ok(Some(Value::NULL))`). Falls back to the sync map driver
/// for hook-free structural keys (e.g. distinct nested maps/arrays).
pub unsafe fn map_try_remove(
    w: &mut OSWorker,
    map: Value,
    key: Value,
) -> Result<Option<Value>, String> {
    if w.has_exception() {
        return Err("cannot run map operation while an exception is pending".to_string());
    }
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return Err("expected map".to_string());
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            let m = w.get_root(r_map);
            let k = w.get_root(r_key);
            w.pop_roots_to(mark);
            return run_sync_map_opt_fallback(w, crate::resumable::MapOpKind::RemoveOpt, m, k);
        }
        Err(FastHashErr::Unhashable(err)) => {
            w.pop_roots_to(mark);
            return Err(err);
        }
    };
    let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    let entries_ptr = unsafe { (*obj).entries };
    let removed = if unsafe { (*obj).len } == 0 || unsafe { *entries_ptr.as_ref().capacity() } == 0
    {
        unsafe { unlock_container(obj) };
        None
    } else {
        let probe_res = match unsafe { map_probe_locked(w, obj, w.get_root(r_key), hash) } {
            Ok(res) => res,
            Err(NeedsResumable) => {
                unsafe { unlock_container(obj) };
                let m = w.get_root(r_map);
                let k = w.get_root(r_key);
                w.pop_roots_to(mark);
                return run_sync_map_opt_fallback(w, crate::resumable::MapOpKind::RemoveOpt, m, k);
            }
        };
        let found = probe_res.is_ok();
        let old_val = unsafe { map_finish_remove_locked(w, obj, probe_res) };
        found.then_some(old_val)
    };
    w.pop_roots_to(mark);
    Ok(removed)
}

/// Removes `key` from `map`, returning the removed value or `Value::NULL` if absent (non-hooked sync path).
pub unsafe fn map_remove(w: &mut OSWorker, map: Value, key: Value) -> Value {
    run_sync_map_op(
        w,
        crate::resumable::MapOpKind::Remove,
        map,
        key,
        Value::NULL,
        |w, m, k, _| unsafe { map_remove_fast(w, m, k) },
    )
}

/// Returns an `ArrayObject` containing all live keys in insertion order.
///
/// Pre-allocates the output array outside the lock, then takes a consistent
/// snapshot under a brief lock critical section (retrying if the map grew
/// concurrently between pre-allocation and lock acquisition).
pub unsafe fn map_keys(w: &mut OSWorker, map: Value) -> Value {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        let unk_ty = w.sentinels().unknown_type;
        return w.alloc_array_val(0, unk_ty);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let key_ty = unsafe { (*obj).key_ty };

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
        let unk_ty = w.sentinels().unknown_type;
        return w.alloc_array_val(0, unk_ty);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);

    loop {
        let obj = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        let len = unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
            as usize;
        let val_ty = unsafe { (*obj).value_ty };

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

/// Mode controlling how [`value_eq_core`] handles `ObjectLayout::Map` and GC rooting.
enum MapEqMode<'a> {
    /// Non-GC mode for `map_probe_locked` / `map_probe_seqlock_attempt`:
    /// bails with [`NeedsResumable`] on `Map`, custom `Equals` hooks, or deep recursion.
    BailOnMap {
        w: &'a OSWorker,
        active: &'a mut Vec<(u64, u64)>,
    },
    /// GC-safe mode for `value_eq_depth_fast` / `EqDriver`:
    /// snapshots maps via [`snapshot_map_entries_rooted`] and tracks rooted `(rl, rr)` pairs.
    WithWorker {
        w: &'a mut OSWorker,
        active: &'a mut Vec<(usize, usize)>,
    },
}

impl MapEqMode<'_> {
    #[inline]
    fn worker(&self) -> &OSWorker {
        match self {
            Self::BailOnMap { w, .. } => w,
            Self::WithWorker { w, .. } => w,
        }
    }

    #[inline]
    fn is_active(&self, lp: u64, rp: u64) -> bool {
        match self {
            Self::BailOnMap { active, .. } => active.iter().any(|&(al, ar)| al == lp && ar == rp),
            Self::WithWorker { w, active } => active.iter().any(|&(rl, rr)| {
                value_raw_payload(w.get_root(rl)) == lp && value_raw_payload(w.get_root(rr)) == rp
            }),
        }
    }
}

/// Compares `0..type_args` `TypeObject` slots of two `InstanceObject`s of the same class.
unsafe fn instance_type_args_eq(
    w: &OSWorker,
    la_raw: *mut u8,
    rb_raw: *mut u8,
    type_args: usize,
) -> bool {
    if type_args == 0 {
        return true;
    }
    let sa = unsafe { instance_slots_ptr(la_raw) };
    let sb = unsafe { instance_slots_ptr(rb_raw) };
    for i in 0..type_args {
        let va = unsafe { (*sa.add(i)).get_relaxed() };
        let vb = unsafe { (*sb.add(i)).get_relaxed() };
        if va.without_borrowed().to_words() == vb.without_borrowed().to_words() {
            continue;
        }
        if unsafe { value_layout(va) } != Some(ObjectLayout::Type)
            || unsafe { value_layout(vb) } != Some(ObjectLayout::Type)
        {
            return false;
        }
        let ta = unsafe { &*value_as_raw_ptr(va).cast::<TypeObject>() };
        let tb = unsafe { &*value_as_raw_ptr(vb).cast::<TypeObject>() };
        if !canonical_types_eq(w, &ta.ty, &tb.ty) {
            return false;
        }
    }
    true
}

/// Compares `ThinPtr<TypeObject>` type-arg slices (used by `RustInstanceObject`,
/// `RealizedFunctionObject`, and `BoundMethodObject`).
unsafe fn type_ptr_slice_eq(
    w: &OSWorker,
    sa: &[ThinPtr<TypeObject>],
    sb: &[ThinPtr<TypeObject>],
) -> bool {
    if sa.len() != sb.len() {
        return false;
    }
    for (ta_ptr, tb_ptr) in sa.iter().zip(sb.iter()) {
        if ta_ptr == tb_ptr {
            continue;
        }
        let ta = unsafe { &ta_ptr.as_ref().ty };
        let tb = unsafe { &tb_ptr.as_ref().ty };
        if !canonical_types_eq(w, ta, tb) {
            return false;
        }
    }
    true
}

/// Fast-path structural-equality node budget before spilling to `EqDriver`
/// (which memoizes proven-equal non-hooked container pairs so shared-child DAGs
/// finish in O(V + E) instead of O(2^N)).
const FAST_EQ_MAX_STEPS: usize = 4096;

/// Non-GC structural equality for map probes; bails with [`NeedsResumable`] on
/// custom `Equals` hooks, nested `Map` keys, or recursion deeper than [`MAX_RECURSION_DEPTH`].
#[inline]
unsafe fn value_eq_no_gc(w: &OSWorker, lhs: Value, rhs: Value) -> Result<bool, NeedsResumable> {
    let mut active = Vec::new();
    let mut mode = MapEqMode::BailOnMap {
        w,
        active: &mut active,
    };
    let mut steps = 0usize;
    unsafe { value_eq_core(&mut mode, lhs, rhs, 0, &mut steps) }
}

/// Fast-path structural equality between two BAML [`Value`]s; bails with
/// [`NeedsResumable`] on custom `Equals`/`Hash` hooks or recursion deeper than [`MAX_RECURSION_DEPTH`].
pub(crate) unsafe fn value_eq_fast(
    w: &mut OSWorker,
    lhs: Value,
    rhs: Value,
) -> Result<bool, NeedsResumable> {
    let mut active = Vec::new();
    unsafe { value_eq_depth_fast(w, lhs, rhs, 0, &mut active) }
}

/// Structural equality between two BAML [`Value`]s (non-hooked sync path).
///
/// Falls back to `value_eq_sync_fallback` when the fast-path recursion or step
/// budget is exhausted so hook-free deep/large/DAG values always return their
/// exact structural equality.
pub unsafe fn value_eq(w: &mut OSWorker, lhs: Value, rhs: Value) -> bool {
    let mark = w.root_mark();
    let r_l = w.push_root(lhs);
    let r_r = w.push_root(rhs);
    let res = match unsafe { value_eq_fast(w, lhs, rhs) } {
        Ok(eq) => eq,
        Err(NeedsResumable) => {
            let l = w.get_root(r_l);
            let r = w.get_root(r_r);
            crate::resumable::value_eq_sync_fallback(w, l, r).unwrap_or(false)
        }
    };
    w.pop_roots_to(mark);
    res
}

pub(crate) unsafe fn value_eq_depth_fast(
    w: &mut OSWorker,
    lhs: Value,
    rhs: Value,
    depth: usize,
    active: &mut Vec<(usize, usize)>,
) -> Result<bool, NeedsResumable> {
    let mut mode = MapEqMode::WithWorker { w, active };
    let mut steps = 0usize;
    unsafe { value_eq_core(&mut mode, lhs, rhs, depth, &mut steps) }
}

/// Single structural equality core shared by `value_eq_depth_fast` and map probes.
///
/// Guarantees:
/// 1. Pointer-identity short-circuit runs BEFORE custom `eq_hook`.
/// 2. Generic class `type_args` are compared BEFORE fields and `eq_hook`.
/// 3. Coinductive cycle guard returns `Ok(true)` for active `(lhs, rhs)` pairs.
/// 4. Recursion at `depth >= MAX_RECURSION_DEPTH` or `*steps >= FAST_EQ_MAX_STEPS`
///    returns `Err(NeedsResumable)` so `EqDriver` finishes arbitrarily deep or
///    shared-child DAG graphs on the heap with memoization.
unsafe fn value_eq_core(
    mode: &mut MapEqMode<'_>,
    lhs: Value,
    rhs: Value,
    depth: usize,
    steps: &mut usize,
) -> Result<bool, NeedsResumable> {
    if lhs.is_null() && rhs.is_null() {
        return Ok(true);
    }
    if lhs.is_omitted() && rhs.is_omitted() {
        return Ok(true);
    }
    if let (Some(a), Some(b)) = (lhs.as_boolean(), rhs.as_boolean()) {
        return Ok(a == b);
    }
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        return Ok(a == b);
    }
    if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        return Ok(a == b || (a.is_nan() && b.is_nan()));
    }
    let ll_opt = unsafe { value_layout(lhs) };
    let rl_opt = unsafe { value_layout(rhs) };
    if ll_opt == Some(ObjectLayout::Cell) || rl_opt == Some(ObjectLayout::Cell) {
        if depth >= MAX_RECURSION_DEPTH || *steps >= FAST_EQ_MAX_STEPS {
            return Err(NeedsResumable);
        }
        *steps += 1;
        let nl = if ll_opt == Some(ObjectLayout::Cell) {
            unsafe {
                (*value_as_raw_ptr(lhs).cast::<CellObject>())
                    .value
                    .get_relaxed()
            }
        } else {
            lhs
        };
        let nr = if rl_opt == Some(ObjectLayout::Cell) {
            unsafe {
                (*value_as_raw_ptr(rhs).cast::<CellObject>())
                    .value
                    .get_relaxed()
            }
        } else {
            rhs
        };
        return unsafe { value_eq_core(mode, nl, nr, depth + 1, steps) };
    }
    let (Some(ll), Some(rl)) = (ll_opt, rl_opt) else {
        return Ok(false);
    };
    if matches!(
        ll,
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice
    ) && matches!(
        rl,
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice
    ) {
        return Ok(unsafe { string_eq(lhs, rhs) });
    }
    if ll != rl {
        return Ok(false);
    }
    // Pointer-identity short-circuit precedes custom `Equals` hooks (NB-26).
    let lp = value_raw_payload(lhs);
    let rp = value_raw_payload(rhs);
    if lp == rp {
        return Ok(true);
    }

    match ll {
        ObjectLayout::BigInt => Ok(unsafe { bigint_eq(lhs, rhs) }),
        ObjectLayout::EnumVariant => {
            let a = value_as_raw_ptr(lhs).cast::<EnumVariantObject>();
            let b = value_as_raw_ptr(rhs).cast::<EnumVariantObject>();
            if unsafe { (*a).owner != (*b).owner } {
                return Ok(false);
            }
            if let Some((iface, method_idx)) = lookup_structural_iface(mode.worker(), HookKind::Eq)
                && unsafe {
                    resolve_custom_interface_method(mode.worker(), lhs, Some(iface), method_idx)
                        .is_some()
                }
            {
                return Err(NeedsResumable);
            }
            Ok(unsafe { (*a).index == (*b).index })
        }
        ObjectLayout::Type => {
            let ta = unsafe { &*value_as_raw_ptr(lhs).cast::<TypeObject>() };
            let tb = unsafe { &*value_as_raw_ptr(rhs).cast::<TypeObject>() };
            Ok(canonical_types_eq(mode.worker(), &ta.ty, &tb.ty))
        }
        ObjectLayout::Bytes => Ok(
            match (unsafe { read_bytes_slice(lhs) }, unsafe {
                read_bytes_slice(rhs)
            }) {
                (Some(sl), Some(sr)) => atomic_bytes_eq(sl, sr),
                _ => false,
            },
        ),
        ObjectLayout::Future => {
            let a = value_as_raw_ptr(lhs).cast::<FutureObject>();
            let b = value_as_raw_ptr(rhs).cast::<FutureObject>();
            let id_a = unsafe { (*a).identity_id.load(Ordering::Acquire) };
            let id_b = unsafe { (*b).identity_id.load(Ordering::Acquire) };
            Ok(id_a != 0 && id_a == id_b)
        }
        ObjectLayout::RealizedFunction => {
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
            if la_ref.function() != rb_ref.function() {
                return Ok(false);
            }
            Ok(unsafe { type_ptr_slice_eq(mode.worker(), la_ref.type_args(), rb_ref.type_args()) })
        }
        ObjectLayout::BoundMethod => {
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
            if la_ref.function() != rb_ref.function() {
                return Ok(false);
            }
            let recv_a = *la_ref.receiver();
            let recv_b = *rb_ref.receiver();
            let same_recv = if let (Some(fa), Some(fb)) = (recv_a.as_float(), recv_b.as_float()) {
                fa == fb || (fa.is_nan() && fb.is_nan())
            } else {
                recv_a.without_borrowed().to_words() == recv_b.without_borrowed().to_words()
            };
            if !same_recv {
                return Ok(false);
            }
            Ok(unsafe { type_ptr_slice_eq(mode.worker(), la_ref.type_args(), rb_ref.type_args()) })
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
            Ok(unsafe {
                ptr::eq(
                    &raw const **la.as_ref().handle(),
                    &raw const **rb.as_ref().handle(),
                )
            })
        }
        ObjectLayout::RustInstance => {
            let la = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(lhs).cast(),
                ))
            };
            let rb = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(rhs).cast(),
                ))
            };
            let (la_ref, rb_ref) = unsafe { (la.as_ref(), rb.as_ref()) };
            let ca = *la_ref.class();
            if ca != *rb_ref.class() {
                return Ok(false);
            }
            if !unsafe { type_ptr_slice_eq(mode.worker(), la_ref.slots(), rb_ref.slots()) } {
                return Ok(false);
            }
            let ca_ref = unsafe { ca.as_ref() };
            if unsafe { has_custom_structural_hook(mode.worker(), ca_ref, lhs, HookKind::Eq) } {
                return Err(NeedsResumable);
            }
            let pa = la_ref.payload();
            let pb = rb_ref.payload();
            if let (Some(va), Some(vb)) = (pa.vtable(), pb.vtable())
                && (ptr::eq(va, vb) || (va.type_id)() == (vb.type_id)())
                && let Some(eq_fn) = va.eq_fn
            {
                return Ok(unsafe { eq_fn(pa.data().cast_const(), pb.data().cast_const()) });
            }
            Ok(false)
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
            if ca != unsafe { *rb.as_ref().class() } {
                return Ok(false);
            }
            let ca_ref = unsafe { ca.as_ref() };
            let type_args = usize::from(*ca_ref.type_args());
            if !unsafe { instance_type_args_eq(mode.worker(), la_raw, rb_raw, type_args) } {
                return Ok(false);
            }
            if unsafe { has_custom_structural_hook(mode.worker(), ca_ref, lhs, HookKind::Eq) } {
                return Err(NeedsResumable);
            }
            if mode.is_active(lp, rp) {
                return Ok(true);
            }
            if depth >= MAX_RECURSION_DEPTH || *steps >= FAST_EQ_MAX_STEPS {
                return Err(NeedsResumable);
            }
            *steps += 1;
            let field_count = usize::from(*ca_ref.field_count());
            unsafe {
                value_eq_instance_fields(mode, lhs, rhs, type_args, field_count, depth, steps)
            }
        }
        ObjectLayout::Tuple => {
            let lt_raw = value_as_raw_ptr(lhs);
            let rt_raw = value_as_raw_ptr(rhs);
            let lt =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(lt_raw.cast())) };
            let rt =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(rt_raw.cast())) };
            let len = unsafe { *lt.as_ref().len() } as usize;
            if len != unsafe { *rt.as_ref().len() } as usize {
                return Ok(false);
            }
            if mode.is_active(lp, rp) {
                return Ok(true);
            }
            if depth >= MAX_RECURSION_DEPTH || *steps >= FAST_EQ_MAX_STEPS {
                return Err(NeedsResumable);
            }
            *steps += 1;
            unsafe { value_eq_tuple_slots(mode, lhs, rhs, len, depth, steps) }
        }
        ObjectLayout::Array => {
            let cur_l = value_as_raw_ptr(lhs).cast::<ArrayObject>();
            let cur_r = value_as_raw_ptr(rhs).cast::<ArrayObject>();
            let (len_l, _) = unsafe { snapshot_array_len_and_storage(cur_l) };
            let (len_r, _) = unsafe { snapshot_array_len_and_storage(cur_r) };
            if len_l != len_r {
                return Ok(false);
            }
            if mode.is_active(lp, rp) {
                return Ok(true);
            }
            if depth >= MAX_RECURSION_DEPTH || *steps >= FAST_EQ_MAX_STEPS {
                return Err(NeedsResumable);
            }
            *steps += 1;
            unsafe { value_eq_array_elems(mode, lhs, rhs, depth, steps) }
        }
        ObjectLayout::Map => {
            let cur_l = value_as_raw_ptr(lhs).cast::<MapObject>();
            let cur_r = value_as_raw_ptr(rhs).cast::<MapObject>();
            let len_l = unsafe {
                (&*(&raw const (*cur_l).len).cast::<AtomicU32>()).load(Ordering::Acquire)
            };
            let len_r = unsafe {
                (&*(&raw const (*cur_r).len).cast::<AtomicU32>()).load(Ordering::Acquire)
            };
            if len_l != len_r {
                return Ok(false);
            }
            if len_l == 0 {
                return Ok(true);
            }
            if mode.is_active(lp, rp) {
                return Ok(true);
            }
            if depth >= MAX_RECURSION_DEPTH || *steps >= FAST_EQ_MAX_STEPS {
                return Err(NeedsResumable);
            }
            *steps += 1;
            match mode {
                MapEqMode::BailOnMap { .. } => Err(NeedsResumable),
                MapEqMode::WithWorker { w, active } => unsafe {
                    value_eq_maps(w, active, lhs, rhs, depth, steps)
                },
            }
        }
        _ => Ok(false),
    }
}

unsafe fn value_eq_instance_fields(
    mode: &mut MapEqMode<'_>,
    lhs: Value,
    rhs: Value,
    type_args: usize,
    field_count: usize,
    depth: usize,
    steps: &mut usize,
) -> Result<bool, NeedsResumable> {
    match mode {
        MapEqMode::BailOnMap { w, active } => {
            let lp = value_raw_payload(lhs);
            let rp = value_raw_payload(rhs);
            let sa = unsafe { instance_slots_ptr(value_as_raw_ptr(lhs)) };
            let sb = unsafe { instance_slots_ptr(value_as_raw_ptr(rhs)) };
            active.push((lp, rp));
            let mut inner = MapEqMode::BailOnMap { w, active };
            for i in 0..field_count {
                let vl = unsafe { (*sa.add(type_args + i)).get_relaxed() };
                let vr = unsafe { (*sb.add(type_args + i)).get_relaxed() };
                match unsafe { value_eq_core(&mut inner, vl, vr, depth + 1, steps) } {
                    Ok(true) => {}
                    other => {
                        if let MapEqMode::BailOnMap { active, .. } = inner {
                            active.pop();
                        }
                        return other;
                    }
                }
            }
            if let MapEqMode::BailOnMap { active, .. } = inner {
                active.pop();
            }
            Ok(true)
        }
        MapEqMode::WithWorker { w, active } => {
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            active.push((rl, rr));
            let mut res = Ok(true);
            for i in 0..field_count {
                let cur_l = value_as_raw_ptr(w.get_root(rl));
                let cur_r = value_as_raw_ptr(w.get_root(rr));
                let vl = unsafe { (*instance_slots_ptr(cur_l).add(type_args + i)).get_relaxed() };
                let vr = unsafe { (*instance_slots_ptr(cur_r).add(type_args + i)).get_relaxed() };
                let mut inner = MapEqMode::WithWorker { w, active };
                match unsafe { value_eq_core(&mut inner, vl, vr, depth + 1, steps) } {
                    Ok(true) => {}
                    other => {
                        res = other;
                        break;
                    }
                }
            }
            active.pop();
            w.pop_roots_to(mark);
            res
        }
    }
}

unsafe fn value_eq_tuple_slots(
    mode: &mut MapEqMode<'_>,
    lhs: Value,
    rhs: Value,
    len: usize,
    depth: usize,
    steps: &mut usize,
) -> Result<bool, NeedsResumable> {
    match mode {
        MapEqMode::BailOnMap { w, active } => {
            let lp = value_raw_payload(lhs);
            let rp = value_raw_payload(rhs);
            let sl = unsafe { tuple_data_ptr(value_as_raw_ptr(lhs)) };
            let sr = unsafe { tuple_data_ptr(value_as_raw_ptr(rhs)) };
            active.push((lp, rp));
            let mut res = Ok(true);
            for i in 0..len {
                let vl = unsafe { (*sl.add(i)).value };
                let vr = unsafe { (*sr.add(i)).value };
                let mut inner = MapEqMode::BailOnMap { w, active };
                match unsafe { value_eq_core(&mut inner, vl, vr, depth + 1, steps) } {
                    Ok(true) => {}
                    other => {
                        res = other;
                        break;
                    }
                }
            }
            active.pop();
            res
        }
        MapEqMode::WithWorker { w, active } => {
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            active.push((rl, rr));
            let mut res = Ok(true);
            for i in 0..len {
                let cur_l = value_as_raw_ptr(w.get_root(rl));
                let cur_r = value_as_raw_ptr(w.get_root(rr));
                let vl = unsafe { (*tuple_data_ptr(cur_l).add(i)).value };
                let vr = unsafe { (*tuple_data_ptr(cur_r).add(i)).value };
                let mut inner = MapEqMode::WithWorker { w, active };
                match unsafe { value_eq_core(&mut inner, vl, vr, depth + 1, steps) } {
                    Ok(true) => {}
                    other => {
                        res = other;
                        break;
                    }
                }
            }
            active.pop();
            w.pop_roots_to(mark);
            res
        }
    }
}

unsafe fn value_eq_array_elems(
    mode: &mut MapEqMode<'_>,
    lhs: Value,
    rhs: Value,
    depth: usize,
    steps: &mut usize,
) -> Result<bool, NeedsResumable> {
    match mode {
        MapEqMode::BailOnMap { w, active } => {
            let lp = value_raw_payload(lhs);
            let rp = value_raw_payload(rhs);
            let aa = value_as_raw_ptr(lhs).cast::<ArrayObject>();
            let ab = value_as_raw_ptr(rhs).cast::<ArrayObject>();
            let (la, sta) = unsafe { snapshot_array_len_and_storage(aa) };
            let (lb, stb) = unsafe { snapshot_array_len_and_storage(ab) };
            if la != lb {
                return Ok(false);
            }
            let da = unsafe { array_storage_data_ptr(sta.addr().as_ptr().cast::<u8>()) };
            let db = unsafe { array_storage_data_ptr(stb.addr().as_ptr().cast::<u8>()) };
            active.push((lp, rp));
            let mut res = Ok(true);
            for i in 0..la {
                let vl = unsafe { (*da.add(i)).get_relaxed() };
                let vr = unsafe { (*db.add(i)).get_relaxed() };
                let mut inner = MapEqMode::BailOnMap { w, active };
                match unsafe { value_eq_core(&mut inner, vl, vr, depth + 1, steps) } {
                    Ok(true) => {}
                    other => {
                        res = other;
                        break;
                    }
                }
            }
            active.pop();
            res
        }
        MapEqMode::WithWorker { w, active } => {
            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            active.push((rl, rr));
            let mut res = Ok(true);
            let mut i = 0usize;
            loop {
                let cur_l = value_as_raw_ptr(w.get_root(rl)).cast::<ArrayObject>();
                let cur_r = value_as_raw_ptr(w.get_root(rr)).cast::<ArrayObject>();
                let (len_l, stl) = unsafe { snapshot_array_len_and_storage(cur_l) };
                let (len_r, str_) = unsafe { snapshot_array_len_and_storage(cur_r) };
                if len_l != len_r {
                    res = Ok(false);
                    break;
                }
                if i >= len_l {
                    break;
                }
                let dl = unsafe { array_storage_data_ptr(stl.addr().as_ptr().cast::<u8>()) };
                let dr = unsafe { array_storage_data_ptr(str_.addr().as_ptr().cast::<u8>()) };
                let vl = unsafe { (*dl.add(i)).get_relaxed() };
                let vr = unsafe { (*dr.add(i)).get_relaxed() };
                let mut inner = MapEqMode::WithWorker { w, active };
                match unsafe { value_eq_core(&mut inner, vl, vr, depth + 1, steps) } {
                    Ok(true) => {}
                    other => {
                        res = other;
                        break;
                    }
                }
                i += 1;
            }
            active.pop();
            w.pop_roots_to(mark);
            res
        }
    }
}

unsafe fn value_eq_maps(
    w: &mut OSWorker,
    active: &mut Vec<(usize, usize)>,
    lhs: Value,
    rhs: Value,
    depth: usize,
    steps: &mut usize,
) -> Result<bool, NeedsResumable> {
    let mark = w.root_mark();
    let rl = w.push_root(lhs);
    let rr = w.push_root(rhs);
    active.push((rl, rr));
    let raw_entries = unsafe { snapshot_map_entries_rooted(w, rl) };
    let entry_roots: Vec<(usize, usize, u32)> = raw_entries
        .into_iter()
        .map(|(k, v, h)| (w.push_root(k), w.push_root(v), h))
        .collect();
    let cur_r = value_as_raw_ptr(w.get_root(rr)).cast::<MapObject>();
    let len_r = unsafe { (&*(&raw const (*cur_r).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
        as usize;
    if entry_roots.len() != len_r {
        active.pop();
        w.pop_roots_to(mark);
        return Ok(false);
    }
    let mut res = Ok(true);
    for (r_ek, r_ev, hash) in entry_roots {
        let other_val = match unsafe { map_lookup_seqlock_fast(w, rr, r_ek, hash) } {
            Ok(Some(v)) => v,
            Ok(None) => {
                res = Ok(false);
                break;
            }
            Err(NeedsResumable) => {
                res = Err(NeedsResumable);
                break;
            }
        };
        let ev = w.get_root(r_ev);
        let mut inner = MapEqMode::WithWorker { w, active };
        match unsafe { value_eq_core(&mut inner, ev, other_val, depth + 1, steps) } {
            Ok(true) => {}
            other => {
                res = other;
                break;
            }
        }
    }
    active.pop();
    w.pop_roots_to(mark);
    res
}

/// Checks whether `val` satisfies `ty` at runtime (BAML `is` operator).
pub unsafe fn is_type(w: &mut OSWorker, val: Value, ty: *const TypeObject) -> bool {
    if ty.is_null() {
        return false;
    }
    let realized = unsafe { &(*ty).ty };
    unsafe { is_type_realized(w, val, realized) }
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

#[inline]
fn is_primitive_sentinel(sentinels: &bex2_heap::Sentinels, ptr: ThinPtr<TypeObject>) -> bool {
    ptr == sentinels.null_type
        || ptr == sentinels.bool_type
        || ptr == sentinels.int_type
        || ptr == sentinels.float_type
        || ptr == sentinels.string_type
        || ptr == sentinels.uint8array_type
        || ptr == sentinels.bigint_type
        || ptr == sentinels.type_type
}

/// Fast O(1) comparison of a runtime `TypeObject` pointer against an expected
/// `RealizedTy<TypeHead>` using permanent sentinel pointers.
/// Returns `Some(true)` on exact pointer equality, `Some(false)` on pairwise-disjoint
/// primitive mismatch, and `None` when canonical `TypeContext::is_subtype` is needed.
#[inline]
fn fast_type_ptr_matches_realized(
    sentinels: &bex2_heap::Sentinels,
    actual: ThinPtr<TypeObject>,
    expected: &RealizedTy<TypeHead>,
) -> Option<bool> {
    let expected_ptr = sentinel_type_ptr_for_realized(sentinels, expected)?;
    if actual == expected_ptr {
        return Some(true);
    }
    if is_primitive_sentinel(sentinels, actual) && is_primitive_sentinel(sentinels, expected_ptr) {
        return Some(false);
    }
    None
}

/// Runtime `val is ty` membership test.
///
/// Mirrors `bex_vm::type_match::value_is_member`: zero-allocation fast paths for
/// primitives, non-generic nominals, and sentinel-typed classes/lists/maps; EVERY
/// remaining compound/generic/container/interface/union/literal/alias test delegates
/// to the single canonical algebra (`baml_type::normalize::TypeContext::is_subtype`
/// via `reflect::value_fits_ty`), ensuring invariant lists/maps/tuples/generics and
/// exact union/alias absorption.
pub(crate) unsafe fn is_type_realized(
    w: &mut OSWorker,
    val: Value,
    ty: &RealizedTy<TypeHead>,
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
            Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
        ),
        RealizedTy::Uint8Array => (unsafe { value_layout(val) }) == Some(ObjectLayout::Bytes),
        RealizedTy::Bigint => (unsafe { value_layout(val) }) == Some(ObjectLayout::BigInt),
        RealizedTy::Type => (unsafe { value_layout(val) }) == Some(ObjectLayout::Type),
        RealizedTy::Class(head, args) if args.is_empty() => unsafe {
            matches_class_head(val, *head)
        },
        RealizedTy::Class(head, args) => {
            if !unsafe { matches_class_head(val, *head) } {
                return false;
            }
            let sentinels = w.sentinels();
            let raw = value_as_raw_ptr(val);
            match unsafe { value_layout(val) } {
                Some(ObjectLayout::Instance) => {
                    let inst = unsafe {
                        ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                    };
                    let ta_count = usize::from(unsafe { *inst.as_ref().type_args() });
                    if ta_count == args.len() {
                        let slots = unsafe { instance_slots_ptr(raw) };
                        let mut all_eq = true;
                        for (i, expected) in args.iter().enumerate() {
                            let tv = unsafe { (*slots.add(i)).get_relaxed() };
                            if unsafe { value_layout(tv) } != Some(ObjectLayout::Type) {
                                all_eq = false;
                                break;
                            }
                            let actual = unsafe {
                                ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(
                                    value_as_raw_ptr(tv).cast(),
                                ))
                            };
                            match fast_type_ptr_matches_realized(sentinels, actual, expected) {
                                Some(true) => {}
                                Some(false) => return false,
                                None => all_eq = false,
                            }
                        }
                        if all_eq {
                            return true;
                        }
                    }
                }
                Some(ObjectLayout::RustInstance) => {
                    let ri = unsafe {
                        ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                    };
                    let slots = unsafe { ri.as_ref() }.slots();
                    if slots.len() == args.len() {
                        let mut all_eq = true;
                        for (&actual, expected) in slots.iter().zip(args.iter()) {
                            match fast_type_ptr_matches_realized(sentinels, actual, expected) {
                                Some(true) => {}
                                Some(false) => return false,
                                None => all_eq = false,
                            }
                        }
                        if all_eq {
                            return true;
                        }
                    }
                }
                _ => {}
            }
            crate::reflect::value_fits_ty(w, val, ty)
        }
        RealizedTy::List(elem) => {
            if unsafe { value_layout(val) } != Some(ObjectLayout::Array) {
                return false;
            }
            let arr = value_as_raw_ptr(val).cast::<ArrayObject>();
            let actual = unsafe { (*arr).ty };
            if let Some(ans) = fast_type_ptr_matches_realized(w.sentinels(), actual, elem) {
                return ans;
            }
            crate::reflect::value_fits_ty(w, val, ty)
        }
        RealizedTy::Map { key, value } => {
            if unsafe { value_layout(val) } != Some(ObjectLayout::Map) {
                return false;
            }
            let map = value_as_raw_ptr(val).cast::<MapObject>();
            let sentinels = w.sentinels();
            let k_res = fast_type_ptr_matches_realized(sentinels, unsafe { (*map).key_ty }, key);
            if k_res == Some(false) {
                return false;
            }
            let v_res =
                fast_type_ptr_matches_realized(sentinels, unsafe { (*map).value_ty }, value);
            if v_res == Some(false) {
                return false;
            }
            if k_res == Some(true) && v_res == Some(true) {
                return true;
            }
            crate::reflect::value_fits_ty(w, val, ty)
        }
        RealizedTy::Enum(head) => unsafe { matches_enum_head(val, *head) },
        RealizedTy::EnumVariant(head, variant_name) => {
            if !unsafe { matches_enum_head(val, *head) } {
                return false;
            }
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            (unsafe { &*(*ev).name }) == variant_name.as_str()
        }
        RealizedTy::Literal(baml_type::Literal::Float(expected_str), _) => val
            .as_float()
            .zip(expected_str.parse::<f64>().ok())
            .is_some_and(|(actual, expected)| actual == expected),
        RealizedTy::Interface(..)
        | RealizedTy::Tuple(_)
        | RealizedTy::Function { .. }
        | RealizedTy::Future(..)
        | RealizedTy::Union(_)
        | RealizedTy::Literal(..)
        | RealizedTy::TypeAlias(_) => crate::reflect::value_fits_ty(w, val, ty),
    }
}

// ============================================================================
// Open-World Virtual Dispatch
// ============================================================================

/// Finds the first [`ImplRuleObject`] in `iface` matching `val` (0 interface type args)
/// through the single canonical `crate::reflect::type_context::RuntimeTypeContext`.
pub unsafe fn resolve_interface_rule(
    w: &OSWorker,
    val: Value,
    iface: ThinPtr<InterfaceObject>,
) -> Option<*const ImplRuleObject> {
    let self_ty = crate::reflect::value_concrete_ty(w, val)?;
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let iface_ref = unsafe { iface.as_ref() };
    let iface_head = unsafe { TypeHead::new(*iface_ref.type_tag(), iface.cast::<Object>()) };
    ctx.resolve_implements_rule(&self_ty, iface_head, &[])
        .map(|(rule, _)| ptr::from_ref(rule))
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
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => {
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
pub(crate) fn sentinel_type_ptr_for_realized(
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
/// Returns `true` when all bound slots in `pat` were directly resolved; returns
/// `false` for nested compound patterns (e.g. `Box<A[]>`) that require canonical
/// substitution through `RuntimeTypeContext`.
unsafe fn bind_direct_type_objs_from_receiver(
    sentinels: &bex2_heap::Sentinels,
    receiver: Value,
    pat: &TyTemplate<TypeHead>,
    out: &mut [Option<Value>],
) -> bool {
    use crate::reflect::type_context::max_slot_in_template;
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
                return max_slot_in_template(inner) == 0;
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
                other => max_slot_in_template(other) == 0,
            }
        }
        TyTemplate::Map { key, value } => {
            if unsafe { value_layout(receiver) } != Some(ObjectLayout::Map) {
                return max_slot_in_template(key) == 0 && max_slot_in_template(value) == 0;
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
                other => max_slot_in_template(other) == 0,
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
                other => max_slot_in_template(other) == 0,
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
                    return pargs.iter().all(|p| max_slot_in_template(p) == 0);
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
                            if max_slot_in_template(other) != 0 {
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
                    return pargs.iter().all(|p| max_slot_in_template(p) == 0);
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
                            if max_slot_in_template(other) != 0 {
                                return false;
                            }
                        }
                    }
                }
                true
            }
            _ => pargs.iter().all(|p| max_slot_in_template(p) == 0),
        },
        TyTemplate::Tuple(pelems) => {
            if unsafe { value_layout(receiver) } != Some(ObjectLayout::Tuple) {
                return pelems.iter().all(|p| max_slot_in_template(p) == 0);
            }
            let raw = value_as_raw_ptr(receiver);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            if len != pelems.len() {
                return pelems.iter().all(|p| max_slot_in_template(p) == 0);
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
                        if max_slot_in_template(other) != 0 {
                            return false;
                        }
                    }
                }
            }
            true
        }
        other => max_slot_in_template(other) == 0,
    }
}

/// Writes `frame` to `out_type_args`. Like the other frame fills, it only reports the count
/// when that is more than `type_arg_cap`.
unsafe fn write_realized_frame_type_args(
    w: &mut OSWorker,
    frame: &[RealizedTy<TypeHead>],
    out_type_args: *mut Value,
    type_arg_cap: usize,
    out_n_frame: *mut usize,
) {
    let n_frame = frame.len();
    if n_frame > type_arg_cap {
        unsafe { write_out(out_n_frame, n_frame) };
        return;
    }
    if n_frame == 0 || out_type_args.is_null() {
        return;
    }
    let root_mark = w.root_mark();
    for ty in frame.iter().take(n_frame) {
        let tv = if let Some(sp) = sentinel_type_ptr_for_realized(w.sentinels(), ty) {
            unsafe { type_obj_val(sp) }
        } else {
            let ptr = w.alloc_type(None, ty.clone());
            unsafe { type_obj_val(ptr) }
        };
        w.push_root(tv);
    }
    for i in 0..n_frame {
        let tv = w.get_root(root_mark + i);
        unsafe { *out_type_args.add(i) = tv };
    }
    w.pop_roots_to(root_mark);
    unsafe { write_out(out_n_frame, n_frame) };
}

#[allow(clippy::too_many_arguments)]
unsafe fn fill_default_method_frame_args(
    w: &mut OSWorker,
    receiver: Value,
    self_ty: RealizedTy<TypeHead>,
    iface_type_args: *const Value,
    effective_iface_args: usize,
    out_type_args: *mut Value,
    type_arg_cap: usize,
    out_n_frame: *mut usize,
) {
    let n_frame = 1 + effective_iface_args;
    if n_frame > type_arg_cap {
        unsafe { write_out(out_n_frame, n_frame) };
        return;
    }
    if out_type_args.is_null() {
        return;
    }
    // Fast path: primitive receiver or sentinel `RealizedTy` (zero allocs).
    let sentinel_val =
        unsafe { sentinel_type_val_for_value(w.sentinels(), receiver) }.or_else(|| {
            sentinel_type_ptr_for_realized(w.sentinels(), &self_ty)
                .map(|sp| unsafe { type_obj_val(sp) })
        });
    if let Some(self_ty_val) = sentinel_val {
        unsafe { *out_type_args = self_ty_val };
        for i in 1..n_frame {
            unsafe { *out_type_args.add(i) = *iface_type_args.add(i - 1) };
        }
        unsafe { write_out(out_n_frame, n_frame) };
        return;
    }
    let root_mark = w.root_mark();
    for i in 0..effective_iface_args {
        w.push_root(unsafe { *iface_type_args.add(i) });
    }
    let ptr = w.alloc_type(None, self_ty);
    unsafe { *out_type_args = type_obj_val(ptr) };
    for i in 1..n_frame {
        unsafe { *out_type_args.add(i) = w.get_root(root_mark + (i - 1)) };
    }
    w.pop_roots_to(root_mark);
    unsafe { write_out(out_n_frame, n_frame) };
}

/// Attempts the zero-allocation direct `TypeObject` binding path for an impl
/// method whose `m.frame` consists purely of `TyTemplate::TypeArgRef(slot)`.
#[allow(clippy::too_many_arguments)]
unsafe fn try_fill_direct_impl_frame_args(
    sentinels: &bex2_heap::Sentinels,
    receiver: Value,
    rule: &ImplRuleObject,
    frame_tmpls: &[TyTemplate<TypeHead>],
    iface_type_args: *const Value,
    effective_iface_args: usize,
    out_type_args: *mut Value,
    type_arg_cap: usize,
    out_n_frame: *mut usize,
) -> bool {
    use crate::reflect::type_context::max_slot_in_template;
    let n_frame = frame_tmpls.len();
    if n_frame > type_arg_cap {
        unsafe { write_out(out_n_frame, n_frame) };
        return true;
    }
    if n_frame == 0 || out_type_args.is_null() {
        return true;
    }
    let mut max_needed = 0usize;
    for tmpl in frame_tmpls {
        let TyTemplate::TypeArgRef(slot) = tmpl else {
            return false;
        };
        max_needed = max_needed.max((*slot as usize) + 1);
    }
    let mut stack_direct = [None::<Value>; 16];
    let mut heap_direct: Vec<Option<Value>>;
    let direct: &mut [Option<Value>] = if max_needed <= stack_direct.len() {
        &mut stack_direct[..max_needed]
    } else {
        heap_direct = vec![None; max_needed];
        &mut heap_direct[..]
    };

    if !unsafe {
        bind_direct_type_objs_from_receiver(sentinels, receiver, &rule.for_ty_pattern, direct)
    } {
        return false;
    }
    let rule_iface_args = unsafe { rule.interface_args.as_slice_unchecked() };
    for (i, pat) in rule_iface_args.iter().enumerate() {
        if i >= effective_iface_args {
            break;
        }
        if let TyTemplate::TypeArgRef(slot) = pat {
            let idx = *slot as usize;
            if idx < direct.len() && direct[idx].is_none() {
                direct[idx] = Some(unsafe { *iface_type_args.add(i) });
            }
        } else if max_slot_in_template(pat) > 0 {
            return false;
        }
    }
    for (i, tmpl) in frame_tmpls.iter().enumerate() {
        let TyTemplate::TypeArgRef(slot) = tmpl else {
            return false;
        };
        let Some(tv) = direct.get(*slot as usize).copied().flatten() else {
            return false;
        };
        unsafe { *out_type_args.add(i) = tv };
    }
    unsafe { write_out(out_n_frame, n_frame) };
    true
}

/// Resolves the [`bex2_abi::TrampolineFn`] pointer AND unified leading `frame_type_args`
/// for an interface virtual call without invoking it, keeping zero Rust frames
/// on `BexTaskStack` when the target method suspends or migrates across `OSWorker`s.
///
/// Resolves impl rules and complex `m.frame` substitutions (including generic
/// bounds and `AssociatedTypeProjection`) through the single canonical
/// `crate::reflect::type_context::RuntimeTypeContext`, while preserving a
/// zero-allocation fast path for simple `TypeArgRef` frames and default methods.
///
/// Returns null (with `w.has_exception() == true`) if no implementation exists.
///
/// The method's `out_frame.count` frame type arguments go to `out_type_args`, or, when
/// they are more than `type_arg_cap`, to `out_frame.spilled`.
///
/// A resolution on a primitive, a class instance, an array or a map is
/// remembered per worker (see `WorkerRuntimeHeader::virtual_cache`) and
/// answered from there next time:
///
/// - What is cached is a pure function of the key. Resolution reads the
///   receiver's type (its class and the type objects in its type-argument
///   slots, which `value_concrete_ty` reads), the interface's type arguments,
///   the method index and the frame capacity, and the program's impl rules.
///   The rules do not change: a package arena's static rules are fixed, and
///   nothing in the native runtime installs a dynamic rule (the table is
///   created empty and never written).
/// - An address names one object while the entry lives. Classes with a static
///   type tag, interfaces and functions live in package arenas; type objects
///   are interned until the heap drops, static, or sentinels. The worker keeps
///   the heap alive. Instances of dynamically created classes are not cached.
///   An array's or map's element types are fixed when it is made.
/// - The cached frame is what a fresh resolution writes: type objects taken
///   from the receiver's slots or the interface arguments (the same addresses
///   as in the key), sentinels, or interned results, and interning gives one
///   object per type.
/// - Entries hold no GC values; the cache starts over past
///   `VIRTUAL_CACHE_LIMIT` entries.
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
    out_frame: *mut VirtualFrameArgs,
) -> *const c_void {
    let n_iface_args = if iface_type_args.is_null() {
        0
    } else {
        n_iface_args
    };
    let mut key = [0usize; VIRTUAL_CACHE_KEY_WORDS];
    let key_len = match (iface, out_frame.is_null() && type_arg_cap != 0) {
        (Some(iface_ptr), false) => unsafe {
            virtual_cache_key(
                w,
                receiver,
                iface_ptr,
                iface_type_args,
                n_iface_args,
                method_idx,
                type_arg_cap,
                &mut key,
            )
        },
        _ => None,
    };
    let vc_epoch =
        crate::reflect::program_of(w).map_or(0, |p| p.dynamic_packages().virtual_cache_epoch());
    if vc_epoch != 0 {
        std::thread_local! {
            static LAST_VC_EPOCH: std::cell::Cell<(usize, u64)> = const { std::cell::Cell::new((0, 0)) };
        }
        let w_addr = std::ptr::from_ref(w) as usize;
        let seen = LAST_VC_EPOCH.get();
        if seen != (w_addr, vc_epoch) {
            w.ext.virtual_cache.clear();
            LAST_VC_EPOCH.set((w_addr, vc_epoch));
        }
    }
    if let Some(len) = key_len
        && let Some(VirtualCacheEntry { entry, frame }) = w.ext.virtual_cache.get(&key[..len])
    {
        for (i, &ty) in frame.iter().enumerate() {
            let ty =
                unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(ty as *mut ())) };
            unsafe { *out_type_args.add(i) = type_obj_val(ty) };
        }
        if !out_frame.is_null() {
            unsafe { (*out_frame).count = frame.len() as u64 };
        }
        return *entry as *const c_void;
    }
    unsafe {
        resolve_virtual_miss(
            w,
            receiver,
            iface,
            iface_type_args,
            n_iface_args,
            method_idx,
            out_type_args,
            type_arg_cap,
            out_frame,
            key_len.map(|len| &key[..len]),
        )
    }
}

/// [`resolve_virtual_trampoline`] when the cache has no answer; caches it under `key`. Kept
/// out of line so that a cache hit does not pay for it.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
unsafe fn resolve_virtual_miss(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    iface_type_args: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    out_type_args: *mut Value,
    type_arg_cap: usize,
    out_frame: *mut VirtualFrameArgs,
    key: Option<&[usize]>,
) -> *const c_void {
    let resolve = |w: &mut OSWorker, out: *mut Value, cap: usize, n_frame: &mut usize| unsafe {
        resolve_virtual_uncached(
            w,
            receiver,
            iface,
            iface_type_args,
            n_iface_args,
            method_idx,
            out,
            cap,
            n_frame,
        )
    };
    let mut n_frame = 0usize;
    let entry = resolve(w, out_type_args, type_arg_cap, &mut n_frame);
    if out_frame.is_null() {
        n_frame = 0;
    } else {
        unsafe { (*out_frame).count = n_frame as u64 };
    }
    if entry.is_null() || w.has_exception() {
        return entry;
    }
    if n_frame > type_arg_cap {
        // The first attempt only counted them: nothing was allocated, so `receiver` and
        // `iface_type_args` are still good.
        let appended = usize_from_u64(unsafe { (*out_frame).appended });
        let mut spilled = std::mem::take(&mut w.ext.call_args);
        spilled.clear();
        spilled.resize(n_frame + appended, Value::NULL);
        let entry = resolve(w, spilled.as_mut_ptr(), n_frame, &mut n_frame);
        unsafe { (*out_frame).spilled = AbiPtr::new(spilled.as_ptr()) };
        w.ext.call_args = spilled;
        return entry;
    }
    if let Some(key) = key {
        let frame: Option<Box<[usize]>> = (0..n_frame)
            .map(|i| {
                crate::reflect::type_val_to_ptr(unsafe { *out_type_args.add(i) })
                    .map(|ty| ty.addr().as_ptr() as usize)
            })
            .collect();
        if let Some(frame) = frame {
            let cache = &mut w.ext.virtual_cache;
            if cache.len() >= VIRTUAL_CACHE_LIMIT {
                cache.clear();
            }
            cache.insert(
                key.into(),
                VirtualCacheEntry {
                    entry: entry as usize,
                    frame,
                },
            );
        }
    }
    entry
}

/// The most words a [`resolve_virtual_trampoline`] cache key holds: the
/// program, interface, method and capacity, then the receiver and interface
/// type arguments.
const VIRTUAL_CACHE_KEY_WORDS: usize = 16;
/// The most resolutions a worker caches; past it the cache starts over.
const VIRTUAL_CACHE_LIMIT: usize = 4096;

/// Writes the cache key of a virtual call into `key` and returns its length,
/// when the receiver's type is a primitive, a class with a static type tag,
/// an array or a map, and every type argument it carries and every interface
/// type argument is a type object. The receiver part is [`PRIMITIVE_RECEIVER`]
/// and the primitive's sentinel type, or the class's address followed by the
/// type objects in the instance's type-argument slots, or [`ARRAY_RECEIVER`]
/// and the element type, or [`MAP_RECEIVER`] and the key and value types:
/// everything `value_concrete_ty` and the frame fill read from the receiver.
///
/// A primitive receiver (`null`, `bool`, `int`, `float`, a string, a
/// `uint8array`, a `bigint` or a `type`) contributes only its kind: for these
/// `value_concrete_ty` returns a fixed type with no arguments, the frame fill
/// reads the receiver only through `sentinel_type_val_for_value` (the same
/// sentinel as in the key) or a layout test that a primitive never passes, and
/// no rule pattern can see the value itself.
#[allow(clippy::too_many_arguments)]
unsafe fn virtual_cache_key(
    w: &OSWorker,
    receiver: Value,
    iface: ThinPtr<InterfaceObject>,
    iface_type_args: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    type_arg_cap: usize,
    key: &mut [usize; VIRTUAL_CACHE_KEY_WORDS],
) -> Option<usize> {
    let raw = value_as_raw_ptr(receiver);
    let mut len = 4;
    let mut push = |word: usize| {
        let slot = key.get_mut(len)?;
        *slot = word;
        len += 1;
        Some(())
    };
    match unsafe { value_layout(receiver) } {
        Some(ObjectLayout::Instance) => {
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let inst_ref = unsafe { inst.as_ref() };
            let class = *inst_ref.class();
            if unsafe { class.as_ref() }.type_tag().raw()
                >= baml_type::typetag::DYNAMIC_BASE.cast_unsigned()
            {
                return None;
            }
            push(class.addr().as_ptr() as usize)?;
            let slots = unsafe { instance_slots_ptr(raw) };
            for i in 0..usize::from(*inst_ref.type_args()) {
                let arg = unsafe { (*slots.add(i)).get_relaxed() };
                push(crate::reflect::type_val_to_ptr(arg)?.addr().as_ptr() as usize)?;
            }
        }
        Some(ObjectLayout::Array) => {
            let arr = raw.cast::<ArrayObject>();
            push(ARRAY_RECEIVER)?;
            push(unsafe { (*arr).ty }.addr().as_ptr() as usize)?;
        }
        Some(ObjectLayout::Map) => {
            let map = raw.cast::<MapObject>();
            push(MAP_RECEIVER)?;
            push(unsafe { (*map).key_ty }.addr().as_ptr() as usize)?;
            push(unsafe { (*map).value_ty }.addr().as_ptr() as usize)?;
        }
        _ => {
            let self_ty = unsafe { sentinel_type_val_for_value(w.sentinels(), receiver) }?;
            push(PRIMITIVE_RECEIVER)?;
            push(crate::reflect::type_val_to_ptr(self_ty)?.addr().as_ptr() as usize)?;
        }
    }
    for i in 0..n_iface_args {
        let arg = unsafe { *iface_type_args.add(i) };
        push(crate::reflect::type_val_to_ptr(arg)?.addr().as_ptr() as usize)?;
    }
    key[0] = w.runtime().static_program() as usize;
    key[1] = iface.addr().as_ptr() as usize;
    key[2] = method_idx as usize;
    key[3] = type_arg_cap;
    Some(len)
}

/// Stands for an array receiver in a virtual-call cache key, where a class
/// receiver has its class's address (never this small).
const ARRAY_RECEIVER: usize = 1;
/// Stands for a map receiver in a virtual-call cache key.
const MAP_RECEIVER: usize = 2;
/// Stands for a primitive receiver in a virtual-call cache key; the next word
/// is its sentinel type object.
const PRIMITIVE_RECEIVER: usize = 3;

#[allow(clippy::too_many_arguments)]
unsafe fn resolve_virtual_uncached(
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
    unsafe { write_out(out_n_frame, 0) };
    let Some(iface_ptr) = iface else {
        w.throw_panic(RtPanic::UserPanic(&format!(
            "VirtualCallError: no implementation of `<null>` method #{method_idx}"
        )));
        return ptr::null();
    };
    let idx = method_idx as usize;
    let iface_ref = unsafe { iface_ptr.as_ref() };
    let effective_iface_args = if iface_type_args.is_null() {
        0
    } else {
        n_iface_args
    };
    let mut iface_args = Vec::with_capacity(effective_iface_args);
    for i in 0..effective_iface_args {
        let tv = unsafe { *iface_type_args.add(i) };
        iface_args.push(crate::reflect::read_type_ty(tv).unwrap_or(RealizedTy::Unknown));
    }

    let self_ty = crate::reflect::value_concrete_ty(w, receiver).unwrap_or(RealizedTy::Unknown);
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let iface_head = unsafe { TypeHead::new(*iface_ref.type_tag(), iface_ptr.cast::<Object>()) };

    if let Some((rule, bindings)) = ctx.resolve_implements_rule(&self_ty, iface_head, &iface_args) {
        let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
        if let Some(ArenaOption::Some(m)) = rule_methods.get(idx) {
            let fn_ptr = unsafe { m.function.as_ref().entry.as_ptr().as_ptr().cast_const() };
            let frame_tmpls = unsafe { m.frame.as_slice_unchecked() };
            if !unsafe {
                try_fill_direct_impl_frame_args(
                    w.sentinels(),
                    receiver,
                    rule,
                    frame_tmpls,
                    iface_type_args,
                    effective_iface_args,
                    out_type_args,
                    type_arg_cap,
                    out_n_frame,
                )
            } {
                let mut realized_frame = Vec::with_capacity(frame_tmpls.len());
                for tmpl in frame_tmpls {
                    let Ok(realized) = tmpl.substitute(&bindings, &ctx) else {
                        let iface_name: &str = iface_ref.name();
                        w.throw_panic(RtPanic::UserPanic(&format!(
                            "VirtualCallError: failed to realize frame type args for `{iface_name}` method #{method_idx}"
                        )));
                        return ptr::null();
                    };
                    realized_frame.push(realized);
                }
                unsafe {
                    write_realized_frame_type_args(
                        w,
                        &realized_frame,
                        out_type_args,
                        type_arg_cap,
                        out_n_frame,
                    );
                }
            }
            return fn_ptr.cast::<c_void>();
        }
        if let Some(default_fn) = iface_ref.methods().get(idx).and_then(|m| m.default_fn) {
            let fn_ptr = unsafe { default_fn.as_ref().entry.as_ptr().as_ptr().cast_const() };
            unsafe {
                fill_default_method_frame_args(
                    w,
                    receiver,
                    self_ty,
                    iface_type_args,
                    effective_iface_args,
                    out_type_args,
                    type_arg_cap,
                    out_n_frame,
                );
            }
            return fn_ptr.cast::<c_void>();
        }
    } else if *iface_ref.has_default_impl() != 0
        && effective_iface_args == 0
        && let Some(default_fn) = unsafe { iface_ref.default_impl_methods().as_slice_unchecked() }
            .get(idx)
            .copied()
            .flatten()
    {
        let fn_ptr = unsafe { default_fn.as_ref().entry.as_ptr().as_ptr().cast_const() };
        unsafe {
            fill_default_method_frame_args(
                w,
                receiver,
                self_ty,
                iface_type_args,
                effective_iface_args,
                out_type_args,
                type_arg_cap,
                out_n_frame,
            );
        }
        return fn_ptr.cast::<c_void>();
    } else if *iface_ref.is_tuple_compare() != 0
        && ctx.type_implements(&self_ty, iface_head, &iface_args, &[])
        && let Some(default_fn) = iface_ref.methods().get(idx).and_then(|m| m.default_fn)
    {
        let fn_ptr = unsafe { default_fn.as_ref().entry.as_ptr().as_ptr().cast_const() };
        unsafe {
            fill_default_method_frame_args(
                w,
                receiver,
                self_ty,
                iface_type_args,
                effective_iface_args,
                out_type_args,
                type_arg_cap,
                out_n_frame,
            );
        }
        return fn_ptr.cast::<c_void>();
    } else if let Some((func, realized_frame)) =
        ctx.resolve_derived_clone_method(&self_ty, iface_ptr, &iface_args, method_idx)
    {
        let fn_ptr = unsafe { func.as_ref().entry.as_ptr().as_ptr().cast_const() };
        unsafe {
            write_realized_frame_type_args(
                w,
                &realized_frame,
                out_type_args,
                type_arg_cap,
                out_n_frame,
            );
        }
        return fn_ptr.cast::<c_void>();
    }

    let iface_name: &str = iface_ref.name();
    w.throw_panic(RtPanic::UserPanic(&format!(
        "VirtualCallError: no implementation of `{iface_name}` method #{method_idx}"
    )));
    ptr::null()
}

/// Non-panicking interface field slot resolver for boundary FFI (`bex2_boundary`):
/// returns the 0-based instance slot index (including leading type-arg slots) for
/// `field_idx` of `iface` on `receiver`, or an error tag (`"not_instance"`,
/// `"not_implementing"`, `"field_out_of_range"`).
pub unsafe fn resolve_virtual_field_slot_index(
    w: &OSWorker,
    receiver: Value,
    iface: ThinPtr<InterfaceObject>,
    field_idx: u32,
) -> Result<usize, &'static str> {
    if unsafe { value_layout(receiver) } != Some(ObjectLayout::Instance) {
        return Err("not_instance");
    }
    let Some(self_ty) = crate::reflect::value_concrete_ty(w, receiver) else {
        return Err("not_implementing");
    };
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let Some(rule) = ctx.resolve_rule_for_field(&self_ty, iface) else {
        return Err("not_implementing");
    };
    let field_links = unsafe { rule.field_links.as_slice_unchecked() };
    let Some(&slot) = field_links.get(field_idx as usize) else {
        return Err("field_out_of_range");
    };
    Ok(slot.raw() as usize)
}

/// Reads an interface field from `receiver` via `iface`'s rule `field_links`.
unsafe fn resolve_virtual_field_slot(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    iface_type_args: *const Value,
    n_iface_args: usize,
    field_idx: u32,
) -> Option<(*mut u8, usize)> {
    if unsafe { value_layout(receiver) } != Some(ObjectLayout::Instance) {
        w.throw_panic(RtPanic::UserPanic(
            "VirtualFieldError: receiver is not a class instance",
        ));
        return None;
    }
    let Some(iface_ptr) = iface else {
        w.throw_panic(RtPanic::UserPanic("VirtualFieldError: null interface"));
        return None;
    };
    let Some(self_ty) = crate::reflect::value_concrete_ty(w, receiver) else {
        w.throw_panic(RtPanic::UserPanic(
            "VirtualFieldError: receiver does not implement interface",
        ));
        return None;
    };
    let effective_iface_args = if iface_type_args.is_null() {
        0
    } else {
        n_iface_args
    };
    let mut iface_args = Vec::with_capacity(effective_iface_args);
    for i in 0..effective_iface_args {
        let tv = unsafe { *iface_type_args.add(i) };
        iface_args.push(crate::reflect::read_type_ty(tv).unwrap_or(RealizedTy::Unknown));
    }
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    let rule = if iface_args.is_empty() {
        ctx.resolve_rule_for_field(&self_ty, iface_ptr)
    } else {
        let iface_ref = unsafe { iface_ptr.as_ref() };
        let iface_head =
            unsafe { TypeHead::new(*iface_ref.type_tag(), iface_ptr.cast::<Object>()) };
        ctx.resolve_implements_rule(&self_ty, iface_head, &iface_args)
            .map(|(r, _)| r)
            .or_else(|| ctx.resolve_rule_for_field(&self_ty, iface_ptr))
    };
    let Some(rule) = rule else {
        w.throw_panic(RtPanic::UserPanic(
            "VirtualFieldError: receiver does not implement interface",
        ));
        return None;
    };
    let field_links = unsafe { rule.field_links.as_slice_unchecked() };
    let Some(&slot) = field_links.get(field_idx as usize) else {
        w.throw_panic(RtPanic::InvalidFieldAccess {
            field_index: i64::from(field_idx),
            field_count: i64::try_from(field_links.len()).unwrap_or(i64::MAX),
        });
        return None;
    };
    let slot_idx = slot.raw() as usize;
    let raw = value_as_raw_ptr(receiver);
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let slot_count = usize::from(*inst_ref.type_args()) + usize::from(*inst_ref.fields());
    if slot_idx >= slot_count {
        w.throw_panic(RtPanic::InvalidFieldAccess {
            field_index: i64::try_from(slot_idx).unwrap_or(i64::MAX),
            field_count: i64::try_from(slot_count).unwrap_or(i64::MAX),
        });
        return None;
    }
    Some((raw, slot_idx))
}

pub unsafe fn virtual_field_get(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    iface_type_args: *const Value,
    n_iface_args: usize,
    field_idx: u32,
) -> Value {
    let Some((raw, slot_idx)) = (unsafe {
        resolve_virtual_field_slot(w, receiver, iface, iface_type_args, n_iface_args, field_idx)
    }) else {
        return Value::NULL;
    };
    unsafe { (*instance_slots_ptr(raw).add(slot_idx)).get_relaxed() }
}

/// Writes an interface field on `receiver` via `iface`'s rule `field_links`.
pub unsafe fn virtual_field_set(
    w: &mut OSWorker,
    receiver: Value,
    iface: Option<ThinPtr<InterfaceObject>>,
    iface_type_args: *const Value,
    n_iface_args: usize,
    field_idx: u32,
    val: Value,
) {
    let Some((raw, slot_idx)) = (unsafe {
        resolve_virtual_field_slot(w, receiver, iface, iface_type_args, n_iface_args, field_idx)
    }) else {
        return;
    };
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
    a_hdr: u64,
    a_pay: u64,
    b_hdr: u64,
    b_pay: u64,
    out: *mut Value,
) {
    let val = unsafe {
        string_concat(
            &mut *worker,
            value_from_parts(a_hdr, a_pay),
            value_from_parts(b_hdr, b_pay),
        )
    };
    unsafe { write_out(out, val) };
}

/// Concatenates `count` string `Value`s from `parts` in a single allocation, writing the result to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_concat_many(
    worker: *mut OSWorker,
    parts: *const Value,
    count: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let slice = if count == 0 || parts.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(parts, count) }
    };
    let mut total: usize = 0;
    for &v in slice {
        let s = unsafe { read_str(v).unwrap_or("") };
        total = total.checked_add(s.len()).unwrap_or_else(|| {
            bex2_heap::va_arena::heap_exhausted("heap", format_args!("string length overflow"))
        });
    }
    let val = if total <= SmallStringObject::MAX_LEN {
        let mut buf = [0u8; SmallStringObject::MAX_LEN];
        let mut pos = 0;
        for &v in slice {
            let s = unsafe { read_str(v).unwrap_or("") };
            buf[pos..pos + s.len()].copy_from_slice(s.as_bytes());
            pos += s.len();
        }
        let combined = std::str::from_utf8(&buf[..total]).unwrap_or("");
        w.alloc_string_val(combined)
    } else {
        let mut combined = try_alloc_string_buf(total);
        for &v in slice {
            combined.push_str(unsafe { read_str(v).unwrap_or("") });
        }
        w.alloc_string_val(&combined)
    };
    unsafe { write_out(out, val) };
}

/// Returns the UTF-8 character count of a BAML string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_len(val_hdr: u64, val_pay: u64) -> i64 {
    unsafe { string_len(value_from_parts(val_hdr, val_pay)) }
}

/// Returns the UTF-8 byte length of a BAML string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_byte_len(val_hdr: u64, val_pay: u64) -> i64 {
    unsafe { string_byte_len(value_from_parts(val_hdr, val_pay)) }
}

/// Slices a BAML string by UTF-8 character indices `[start, end)` into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_slice(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let val = unsafe { string_slice(&mut *worker, value_from_parts(val_hdr, val_pay), start, end) };
    unsafe { write_out(out, val) };
}

/// Splits a BAML string into an array of single-character strings into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_chars(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    out: *mut Value,
) {
    let val = unsafe { string_chars(&mut *worker, value_from_parts(val_hdr, val_pay)) };
    unsafe { write_out(out, val) };
}

/// Compares two BAML strings for UTF-8 byte equality.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_eq(a_hdr: u64, a_pay: u64, b_hdr: u64, b_pay: u64) -> bool {
    unsafe {
        string_eq(
            value_from_parts(a_hdr, a_pay),
            value_from_parts(b_hdr, b_pay),
        )
    }
}

/// Lexicographically compares two BAML strings, returning `-1` (`a < b`), `0` (`==`), or `1` (`>`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_cmp(a_hdr: u64, a_pay: u64, b_hdr: u64, b_pay: u64) -> i64 {
    let sa = unsafe { read_str(value_from_parts(a_hdr, a_pay)) }.unwrap_or("");
    let sb = unsafe { read_str(value_from_parts(b_hdr, b_pay)) }.unwrap_or("");
    match sa.cmp(sb) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// Returns the length of an `ArrayObject`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_len(arr_hdr: u64, arr_pay: u64) -> i64 {
    unsafe { array_len(value_from_parts(arr_hdr, arr_pay)) }
}

/// Wait-free bounds-checked array read into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_get(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    index: i64,
    out: *mut Value,
) {
    let val = unsafe { array_get(&mut *worker, value_from_parts(arr_hdr, arr_pay), index) };
    unsafe { write_out(out, val) };
}

/// Bounds-checked array write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_set(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    index: i64,
    val_hdr: u64,
    val_pay: u64,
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

/// Appends a value to an array and returns the new length computed under `LOCKED`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_push(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    val_hdr: u64,
    val_pay: u64,
) -> i64 {
    unsafe {
        array_push(
            &mut *worker,
            value_from_parts(arr_hdr, arr_pay),
            value_from_parts(val_hdr, val_pay),
        )
    }
}

/// [`array_push_local`]: appends to an array no other thread can reach.
///
/// # Safety
/// As for [`array_push_local`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_push_local(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    val_hdr: u64,
    val_pay: u64,
) -> i64 {
    unsafe {
        array_push_local(
            &mut *worker,
            value_from_parts(arr_hdr, arr_pay),
            value_from_parts(val_hdr, val_pay),
        )
    }
}

/// [`array_release_fields`]: frees the large array storages of a dead object.
///
/// # Safety
/// As for [`array_release_fields`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_release_fields(
    worker: *mut OSWorker,
    holder_hdr: u64,
    holder_pay: u64,
) {
    unsafe { array_release_fields(&mut *worker, value_from_parts(holder_hdr, holder_pay)) }
}

/// [`array_release_local`]: frees the large storage of a dead array.
///
/// # Safety
/// As for [`array_release_local`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_release_local(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
) {
    unsafe { array_release_local(&mut *worker, value_from_parts(arr_hdr, arr_pay)) }
}

/// Answers `baml.future._task_report(future_id) -> string`: snapshots live tasks
/// under Stop-The-World and formats the transitive wait graph and deadlock cycles
/// holding up `future_id`'s task, or `""` when settled / not found.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_task_report(
    worker: *mut OSWorker,
    future_id: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let report = if let Some(sched) = bex2_scheduler::BexScheduler::from_worker(w) {
        let sched_ptr = ptr::from_ref(sched);
        // SAFETY: `sched` outlives `worker` while this runtime call executes.
        unsafe { (*sched_ptr).task_report_for_future(w, future_id) }
    } else {
        String::new()
    };
    let val = w.alloc_string_val(&report);
    unsafe { write_out(out, val) };
}

/// Answers `baml.future._task_stack(future_id) -> baml.errors.StackTrace?`:
/// snapshots the live task settling `future_id` under Stop-The-World and returns
/// its user stack frames (outermost-first), or `Value::NULL` when settled / not found.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_task_stack(
    worker: *mut OSWorker,
    future_id: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let frames = if let Some(sched) = bex2_scheduler::BexScheduler::from_worker(w) {
        let sched_ptr = ptr::from_ref(sched);
        // SAFETY: `sched` outlives `worker` while this runtime call executes.
        unsafe { (*sched_ptr).task_stack_for_future(w, future_id) }
    } else {
        None
    };
    let val = match frames {
        Some(f) => w.alloc_stack_trace_val(&f),
        None => Value::NULL,
    };
    unsafe { write_out(out, val) };
}

/// Pops the last element of an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_pop(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    out: *mut Value,
) {
    let val = unsafe { array_pop(&mut *worker, value_from_parts(arr_hdr, arr_pay)) };
    unsafe { write_out(out, val) };
}

/// Clears all elements from an array (`len = 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_clear(worker: *mut OSWorker, arr_hdr: u64, arr_pay: u64) {
    unsafe {
        array_clear(&mut *worker, value_from_parts(arr_hdr, arr_pay));
    }
}

/// Slices an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_slice(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let val = unsafe { array_slice(&mut *worker, value_from_parts(arr_hdr, arr_pay), start, end) };
    unsafe { write_out(out, val) };
}

/// Reverses an array into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_reverse(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    out: *mut Value,
) {
    let val = unsafe { array_reverse(&mut *worker, value_from_parts(arr_hdr, arr_pay)) };
    unsafe { write_out(out, val) };
}

/// Concatenates two arrays into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_reverse_in_place(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
) {
    unsafe { array_reverse_in_place(&mut *worker, value_from_parts(arr_hdr, arr_pay)) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_concat(
    worker: *mut OSWorker,
    a_hdr: u64,
    a_pay: u64,
    b_hdr: u64,
    b_pay: u64,
    out: *mut Value,
) {
    let val = unsafe {
        array_concat(
            &mut *worker,
            value_from_parts(a_hdr, a_pay),
            value_from_parts(b_hdr, b_pay),
        )
    };
    unsafe { write_out(out, val) };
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
            ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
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
pub unsafe extern "C" fn baml_rt_is_truthy(val_hdr: u64, val_pay: u64) -> u8 {
    u8::from(unsafe { is_truthy(value_from_parts(val_hdr, val_pay)) })
}

/// Runtime type test (`x is T`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_is_type(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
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
    recv_hdr: u64,
    recv_pay: u64,
    iface: *const u8,
    iface_type_args: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    out_type_args: *mut Value,
    type_arg_cap: usize,
    out_frame: *mut VirtualFrameArgs,
) -> *const c_void {
    let iface = unsafe { ThinPtr::<InterfaceObject>::from_raw_addr(iface) };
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
            out_frame,
        )
    }
}

/// Reads an interface field from `receiver` into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_field_get(
    worker: *mut OSWorker,
    recv_hdr: u64,
    recv_pay: u64,
    iface: *const u8,
    iface_type_args: *const Value,
    n_iface_args: usize,
    field_idx: u32,
    out: *mut Value,
) {
    let iface = unsafe { ThinPtr::<InterfaceObject>::from_raw_addr(iface) };
    let val = unsafe {
        virtual_field_get(
            &mut *worker,
            value_from_parts(recv_hdr, recv_pay),
            iface,
            iface_type_args,
            n_iface_args,
            field_idx,
        )
    };
    unsafe { write_out(out, val) };
}

/// Writes an interface field on `receiver`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_virtual_field_set(
    worker: *mut OSWorker,
    recv_hdr: u64,
    recv_pay: u64,
    iface: *const u8,
    iface_type_args: *const Value,
    n_iface_args: usize,
    field_idx: u32,
    val_hdr: u64,
    val_pay: u64,
) {
    let iface = unsafe { ThinPtr::<InterfaceObject>::from_raw_addr(iface) };
    unsafe {
        virtual_field_set(
            &mut *worker,
            value_from_parts(recv_hdr, recv_pay),
            iface,
            iface_type_args,
            n_iface_args,
            field_idx,
            value_from_parts(val_hdr, val_pay),
        );
    }
}

// ============================================================================
// Exceptions, Traps & Error Context Formatting
// ============================================================================

/// Raises `val` as a new pending exception on `worker` with an eagerly allocated
/// `baml.errors.Context` (retargeting any active `preserve_error_context` transfer
/// or chaining onto `worker.ext.handling_ctx`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_throw(worker: *mut OSWorker, val_hdr: u64, val_pay: u64) {
    unsafe { (*worker).raise_exception(value_from_parts(val_hdr, val_pay)) };
}

/// Rethrows `val` with its existing `baml.errors.Context`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_rethrow(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    ctx_hdr: u64,
    ctx_pay: u64,
) {
    unsafe {
        (*worker).rethrow_exception(
            value_from_parts(val_hdr, val_pay),
            value_from_parts(ctx_hdr, ctx_pay),
        );
    }
}

/// Cold trap handler for Cranelift-compiled code.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_trap(worker: *mut OSWorker, trap_code: u8, arg0: i64, arg1: i64) {
    let w = unsafe { &mut *worker };
    match RtTrap::from_u8(trap_code) {
        Some(RtTrap::DivisionByZero) => w.throw_panic(RtPanic::DivisionByZero {
            dividend: Value::int(arg0),
        }),
        Some(RtTrap::NegativeBitShift) => {
            w.throw_panic(RtPanic::NegativeBitShift(&format!(
                "negative shift count: {arg0}"
            )));
        }
        Some(RtTrap::IndexOutOfBounds) => w.throw_panic(RtPanic::IndexOutOfBounds {
            index: arg0,
            length: arg1,
        }),
        Some(RtTrap::Unreachable) => {
            w.throw_panic(RtPanic::Unreachable("unreachable code executed"));
        }
        None => w.throw_panic(RtPanic::Unreachable(&format!(
            "unknown runtime trap code {trap_code}"
        ))),
    }
}

/// Reads field slot `field_idx` of an `InstanceObject` if present.
#[inline]
pub(crate) unsafe fn read_inst_slot(val: Value, field_idx: usize) -> Option<Value> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let cls_ref = unsafe { inst.as_ref().class().as_ref() };
    if field_idx >= usize::from(*cls_ref.field_count()) {
        return None;
    }
    let base = usize::from(*cls_ref.type_args());
    Some(unsafe { (*instance_slots_ptr(raw).add(base + field_idx)).get_relaxed() })
}

/// Formats a `baml.errors.StackTrace` instance matching VM `format_traceback`.
pub(crate) unsafe fn format_stack_trace_value(trace_val: Value) -> String {
    use std::fmt::Write as _;
    let Some(frames_val) = (unsafe { read_inst_slot(trace_val, 0) }) else {
        return String::new();
    };
    if unsafe { value_layout(frames_val) } != Some(ObjectLayout::Array) {
        return String::new();
    }
    let arr = value_as_raw_ptr(frames_val).cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
    if len == 0 {
        return String::new();
    }
    let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
    let mut out = String::new();
    for i in 0..len {
        let frame_val = unsafe { (*data.add(i)).get_relaxed() };
        let file = unsafe { read_inst_slot(frame_val, 0).and_then(|v| read_str(v)) }.unwrap_or("");
        let line = unsafe { read_inst_slot(frame_val, 1) }
            .and_then(Value::as_int)
            .unwrap_or(0);
        let func = unsafe { read_inst_slot(frame_val, 2).and_then(|v| read_str(v)) }.unwrap_or("");
        if out.is_empty() {
            let _ = writeln!(out, "Traceback (most recent call last):");
        }
        if file.is_empty() && line == 0 {
            let _ = writeln!(out, "  in {func}");
        } else {
            let _ = writeln!(out, "  File \"{file}\", line {line}, in {func}");
        }
    }
    out.trim_end().to_string()
}

/// `baml.errors.StackTrace._to_string_impl(self) -> string` (`FallibleHeapOp::StackTraceToString`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_stack_trace_to_string(
    worker: *mut OSWorker,
    hdr: u64,
    pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let text = unsafe { format_stack_trace_value(value_from_parts(hdr, pay)) };
    let res = w.alloc_string_val(&text);
    unsafe { write_out(out, res) };
}

/// IEEE-754 floating-point remainder (`a % b`).
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_fmod(a: f64, b: f64) -> f64 {
    a % b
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

/// Reads the canonical signed two's-complement little-endian `u64` limbs of a `BigInt`
/// (or `int`) [`Value`] without allocating.
#[inline]
unsafe fn bigint_canonical_limbs(val: Value, scratch: &mut [u64; 1]) -> &[u64] {
    if let Some(i) = val.as_int() {
        scratch[0] = i.cast_unsigned();
        return &scratch[..];
    }
    if unsafe { value_layout(val) } == Some(ObjectLayout::BigInt) {
        let raw = value_as_raw_ptr(val);
        let obj = unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
        #[allow(clippy::cast_possible_truncation)]
        let mut len = unsafe { *obj.as_ref().limb_count() } as usize;
        if len > 0 {
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), len) };
            while len > 1 {
                let top = limbs[len - 1];
                let prev_sign = limbs[len - 2] >> 63;
                if (top == 0 && prev_sign == 0) || (top == u64::MAX && prev_sign == 1) {
                    len -= 1;
                } else {
                    break;
                }
            }
            return &limbs[..len];
        }
    }
    scratch[0] = 0;
    &scratch[..]
}

/// The canonical limbs of a `BigInt` (or `int`) [`Value`].
pub(crate) unsafe fn bigint_limbs(val: Value) -> Vec<u64> {
    let mut scratch = [0];
    unsafe { bigint_canonical_limbs(val, &mut scratch) }.to_vec()
}

/// Returns `Some(i64)` if `val` is an `int` or a 1-limb `BigIntObject`.
#[inline]
unsafe fn bigint_as_i64(val: Value) -> Option<i64> {
    let mut scratch = [0u64; 1];
    let limbs = unsafe { bigint_canonical_limbs(val, &mut scratch) };
    (limbs.len() == 1).then(|| limbs[0].cast_signed())
}

/// Allocates a canonical two's-complement [`BigIntObject`] from a `num_bigint::BigInt`.
pub fn alloc_num_bigint(w: &mut OSWorker, v: &BigInt) -> Value {
    if let Ok(n) = i128::try_from(v) {
        return w.alloc_bigint_i128_val(n);
    }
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
    if limb_count <= 8 {
        let mut limbs = [0u64; 8];
        for (dst, chunk) in limbs.iter_mut().zip(bytes.chunks(8)) {
            let mut buf = [sign_ext; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            *dst = u64::from_le_bytes(buf);
        }
        return w.alloc_bigint_val(&limbs[..limb_count]);
    }
    let mut limbs = Vec::with_capacity(limb_count);
    for chunk in bytes.chunks(8) {
        let mut buf = [sign_ext; 8];
        buf[..chunk.len()].copy_from_slice(chunk);
        limbs.push(u64::from_le_bytes(buf));
    }
    w.alloc_bigint_val(&limbs)
}

/// Evaluates a `BigInt` binary arithmetic/bitwise op with a zero-alloc 1-limb `i128` fast path.
/// Shared by `baml_rt_bigint_binop` and `dispatch_binary_op_fast`.
pub(crate) unsafe fn eval_bigint_op(
    w: &mut OSWorker,
    op: BigintOp,
    lhs: Value,
    rhs: Value,
) -> Value {
    if let (Some(a64), Some(b64)) = (unsafe { bigint_as_i64(lhs) }, unsafe { bigint_as_i64(rhs) }) {
        let a = i128::from(a64);
        let b = i128::from(b64);
        match op {
            BigintOp::Add => return w.alloc_bigint_i128_val(a + b),
            BigintOp::Sub => return w.alloc_bigint_i128_val(a - b),
            BigintOp::Mul => return w.alloc_bigint_i128_val(a * b),
            BigintOp::Div => {
                if b == 0 {
                    let dividend = if lhs.as_int().is_some() {
                        w.alloc_bigint_i128_val(a)
                    } else {
                        lhs
                    };
                    w.throw_panic(RtPanic::DivisionByZero { dividend });
                    return Value::NULL;
                }
                return w.alloc_bigint_i128_val(a / b);
            }
            BigintOp::Mod => {
                if b == 0 {
                    let dividend = if lhs.as_int().is_some() {
                        w.alloc_bigint_i128_val(a)
                    } else {
                        lhs
                    };
                    w.throw_panic(RtPanic::DivisionByZero { dividend });
                    return Value::NULL;
                }
                return w.alloc_bigint_i128_val(a % b);
            }
            BigintOp::BitAnd => return w.alloc_bigint_i128_val(a & b),
            BigintOp::BitOr => return w.alloc_bigint_i128_val(a | b),
            BigintOp::BitXor => return w.alloc_bigint_i128_val(a ^ b),
            BigintOp::Shl => {
                if b64 < 0 {
                    w.throw_panic(RtPanic::NegativeBitShift(&format!(
                        "negative shift count: {b64}"
                    )));
                    return Value::NULL;
                }
                if b64 <= 63 {
                    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                    return w.alloc_bigint_i128_val(a << (b64 as u32));
                }
            }
            BigintOp::Shr => {
                if b64 < 0 {
                    w.throw_panic(RtPanic::NegativeBitShift(&format!(
                        "negative shift count: {b64}"
                    )));
                    return Value::NULL;
                }
                if b64 >= 64 {
                    return w.alloc_bigint_i128_val(if a64 < 0 { -1 } else { 0 });
                }
                #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                return w.alloc_bigint_i128_val(a >> (b64 as u32));
            }
        }
    }

    let a = unsafe { bigint_to_num(lhs) };
    let b = unsafe { bigint_to_num(rhs) };
    let zero = BigInt::from(0);
    let res = match op {
        BigintOp::Add | BigintOp::Sub => {
            // A sum is at most one bit wider than its operands, so unlike a
            // product it is cheap to build before measuring it.
            let (res, message) = if op == BigintOp::Add {
                (
                    a + b,
                    "bigint add: result would exceed the bigint size limit",
                )
            } else {
                (
                    a - b,
                    "bigint sub: result would exceed the bigint size limit",
                )
            };
            if res.bits() > baml_type::MAX_BIGINT_BITS {
                w.throw_panic(RtPanic::AllocFailure(message));
                return Value::NULL;
            }
            res
        }
        BigintOp::Mul => {
            if a.bits().saturating_add(b.bits()) > baml_type::MAX_BIGINT_BITS {
                w.throw_panic(RtPanic::AllocFailure(
                    "bigint mul: result would exceed the bigint size limit",
                ));
                return Value::NULL;
            }
            a * b
        }
        BigintOp::Div => {
            if b == zero {
                let dividend = if lhs.as_int().is_some() {
                    alloc_num_bigint(w, &a)
                } else {
                    lhs
                };
                w.throw_panic(RtPanic::DivisionByZero { dividend });
                return Value::NULL;
            }
            a / b
        }
        BigintOp::Mod => {
            if b == zero {
                let dividend = if lhs.as_int().is_some() {
                    alloc_num_bigint(w, &a)
                } else {
                    lhs
                };
                w.throw_panic(RtPanic::DivisionByZero { dividend });
                return Value::NULL;
            }
            a % b
        }
        BigintOp::BitAnd => a & b,
        BigintOp::BitOr => a | b,
        BigintOp::BitXor => a ^ b,
        BigintOp::Shl => {
            if b.sign() == Sign::Minus {
                w.throw_panic(RtPanic::NegativeBitShift(&format!(
                    "negative shift count: {b}"
                )));
                return Value::NULL;
            }
            let within_limit = u64::try_from(&b).ok().and_then(|sh| {
                (a.bits().saturating_add(sh) <= baml_type::MAX_BIGINT_BITS)
                    .then(|| usize::try_from(sh).ok())
                    .flatten()
            });
            let Some(sh) = within_limit else {
                w.throw_panic(RtPanic::AllocFailure(
                    "bigint shl: result would exceed the bigint size limit",
                ));
                return Value::NULL;
            };
            a << sh
        }
        BigintOp::Shr => {
            if b.sign() == Sign::Minus {
                w.throw_panic(RtPanic::NegativeBitShift(&format!(
                    "negative shift count: {b}"
                )));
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
    };
    alloc_num_bigint(w, &res)
}

/// Compares two `BIGINT` values for exact equality.
pub(crate) unsafe fn bigint_eq(a: Value, b: Value) -> bool {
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
    unsafe { write_out(out, val) };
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
    unsafe { write_out(out, val) };
}

/// Evaluates a `BigInt` binary arithmetic/bitwise op via [`BigintOp`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_binop(
    worker: *mut OSWorker,
    op: u32,
    lhs_hdr: u64,
    lhs_pay: u64,
    rhs_hdr: u64,
    rhs_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some(op) = u8::try_from(op).ok().and_then(BigintOp::from_u8) else {
        w.throw_panic(RtPanic::Unreachable("invalid BigintOp tag"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let lhs_val = value_from_parts(lhs_hdr, lhs_pay);
    let rhs_val = value_from_parts(rhs_hdr, rhs_pay);
    let val = unsafe { eval_bigint_op(w, op, lhs_val, rhs_val) };
    unsafe { write_out(out, val) };
}

/// Compares two `BigInt` values without allocating, returning `-1` (`lhs < rhs`), `0` (`==`), or `1` (`>`).
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_bigint_cmp(
    lhs_hdr: u64,
    lhs_pay: u64,
    rhs_hdr: u64,
    rhs_pay: u64,
) -> i64 {
    let mut sa = [0u64; 1];
    let mut sb = [0u64; 1];
    let a = unsafe { bigint_canonical_limbs(value_from_parts(lhs_hdr, lhs_pay), &mut sa) };
    let b = unsafe { bigint_canonical_limbs(value_from_parts(rhs_hdr, rhs_pay), &mut sb) };
    let a_neg = (a[a.len() - 1] >> 63) != 0;
    let b_neg = (b[b.len() - 1] >> 63) != 0;
    if a_neg != b_neg {
        return if a_neg { -1 } else { 1 };
    }
    if a.len() != b.len() {
        let more_a = a.len() > b.len();
        return if more_a ^ a_neg { 1 } else { -1 };
    }
    for i in (0..a.len()).rev() {
        match a[i].cmp(&b[i]) {
            std::cmp::Ordering::Less => return -1,
            std::cmp::Ordering::Greater => return 1,
            std::cmp::Ordering::Equal => {}
        }
    }
    0
}

/// Negates a `BigInt` value (`-x`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bigint_neg(
    worker: *mut OSWorker,
    hdr: u64,
    pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(hdr, pay);
    let res = if let Some(a64) = unsafe { bigint_as_i64(val) } {
        w.alloc_bigint_i128_val(-i128::from(a64))
    } else {
        let v = -unsafe { bigint_to_num(val) };
        alloc_num_bigint(w, &v)
    };
    unsafe { write_out(out, res) };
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
    unsafe { write_out(out, res) };
}

/// The allocated value, or null with `AllocFailure` raised if there was no room.
/// A length that does not fit in `usize` (possible on wasm32) belongs here too:
/// it is too large, not negative.
fn or_alloc_failure(w: &mut OSWorker, allocated: Option<Value>, message: &str) -> Value {
    allocated.unwrap_or_else(|| {
        w.throw_panic(RtPanic::AllocFailure(message));
        Value::NULL
    })
}

/// Allocates a zero-filled non-moving [`BytesObject`] of `size` bytes (`uint8array.zeroes`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_zeroes(worker: *mut OSWorker, size: i64, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let res = if size < 0 {
        w.throw_error(RtError::InvalidArgument("uint8array.zeroes: negative size"));
        Value::NULL
    } else {
        let bytes = usize::try_from(size)
            .ok()
            .and_then(|n| w.try_alloc_zeroed_bytes(n))
            .map(|obj| unsafe { Value::object(TAG_OBJ_BYTES, obj.cast::<Object>()) });
        or_alloc_failure(w, bytes, "uint8array.zeroes: allocation failed")
    };
    unsafe { write_out(out, res) };
}

/// Concatenates two [`BytesObject`]s (`a.concat(b)`), returning a new non-moving [`BytesObject`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_concat(
    worker: *mut OSWorker,
    a_hdr: u64,
    a_pay: u64,
    b_hdr: u64,
    b_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let a = value_from_parts(a_hdr, a_pay);
    let b = value_from_parts(b_hdr, b_pay);
    let sa = unsafe { read_bytes_slice(a).unwrap_or(&[]) };
    let sb = unsafe { read_bytes_slice(b).unwrap_or(&[]) };
    let mut buf = Vec::with_capacity(sa.len().saturating_add(sb.len()));
    buf.extend(sa.iter().map(|x| x.load(Ordering::Acquire)));
    buf.extend(sb.iter().map(|x| x.load(Ordering::Acquire)));
    let arc = ThinArc::<[u8]>::from(buf.as_slice());
    let res = w.alloc_bytes_arc_val(arc);
    unsafe { write_out(out, res) };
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
    hdr: u64,
    pay: u64,
    start: i64,
    end: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(hdr, pay);
    let bytes = unsafe { read_bytes_slice(val).unwrap_or(&[]) };
    let lo = clamp_slice_index(start, bytes.len());
    let hi = clamp_slice_index(end, bytes.len());
    let owned = if lo < hi {
        copy_atomic_bytes(&bytes[lo..hi])
    } else {
        Vec::new()
    };
    let arc = ThinArc::<[u8]>::from(owned.as_slice());
    let res = w.alloc_bytes_arc_val(arc);
    unsafe { write_out(out, res) };
}

/// Converts a BAML `string` (`SMOL_STRING | STRING | STRING_SLICE`) into a [`BytesObject`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_to_utf8(
    worker: *mut OSWorker,
    hdr: u64,
    pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(hdr, pay);
    // Copy into ThinArc<[u8]> BEFORE allocating the BytesObject shell so GC cannot move `val`.
    let arc = ThinArc::<[u8]>::from(unsafe { read_string_bytes(val).unwrap_or(&[]) });
    let res = w.alloc_bytes_arc_val(arc);
    unsafe { write_out(out, res) };
}

/// Decodes a [`BytesObject`] into a BAML `string`, throwing if the bytes are not valid UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_string_from_utf8(
    worker: *mut OSWorker,
    hdr: u64,
    pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(hdr, pay);
    let bytes = copy_atomic_bytes(unsafe { read_bytes_slice(val).unwrap_or(&[]) });
    let Ok(valid_str) = String::from_utf8(bytes) else {
        w.throw_error(RtError::InvalidArgument(
            "string.from_utf8: invalid UTF-8 sequence",
        ));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let res = w.alloc_string_val(&valid_str);
    unsafe { write_out(out, res) };
}

/// Lossily decodes a [`BytesObject`] into a BAML `string` (`Uint8Array.to_string`),
/// replacing each invalid UTF-8 sequence with U+FFFD (`\u{FFFD}`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_to_string_lossy(
    worker: *mut OSWorker,
    hdr: u64,
    pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(hdr, pay);
    let bytes = copy_atomic_bytes(unsafe { read_bytes_slice(val).unwrap_or(&[]) });
    let decoded = String::from_utf8_lossy(&bytes).into_owned();
    let res = w.alloc_string_val(&decoded);
    unsafe { write_out(out, res) };
}

// ============================================================================
// Extended Container, Bytes & Deep-Copy HeapOp Helpers (Design B2)
// ============================================================================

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

/// Allocates an empty array with capacity for `len` elements and element type `elem_ty`.
/// Zero or negative `len` returns an empty typed array; a `len` that does not fit
/// in the heap raises `AllocFailure`.
pub unsafe fn array_with_capacity(
    w: &mut OSWorker,
    len: i64,
    elem_ty: ThinPtr<TypeObject>,
) -> Value {
    if len <= 0 {
        return w.alloc_array_val(0, elem_ty);
    }
    let n = usize::try_from(len).unwrap_or(usize::MAX);
    let allocated = w.try_alloc_array_val(n, elem_ty);
    or_alloc_failure(w, allocated, "Array.filled: allocation failed")
}

/// Allocates a new array of `len` elements, each holding `value`, with element type `elem_ty`.
/// Zero or negative `len` returns an empty typed array (`NB-20`, `NB-41`); a `len`
/// that does not fit in the heap raises `AllocFailure`.
pub unsafe fn array_filled(
    w: &mut OSWorker,
    len: i64,
    value: Value,
    elem_ty: ThinPtr<TypeObject>,
) -> Value {
    if len <= 0 {
        return w.alloc_array_val(0, elem_ty);
    }
    let mark = w.root_mark();
    let r_val = w.push_root(value);
    let n = usize::try_from(len).unwrap_or(usize::MAX);
    let allocated = w.try_alloc_array_val(n, elem_ty);
    let arr_val = or_alloc_failure(w, allocated, "Array.filled: allocation failed");
    if arr_val.is_null() {
        w.pop_roots_to(mark);
        return arr_val;
    }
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
    unsafe { array_try_remove_at(w, arr, index) }.unwrap_or(Value::NULL)
}

/// [`array_remove_at`] that returns `Err(len)` if `index` is out of bounds
/// (or `Err(0)` if `arr` is not an array).
pub unsafe fn array_try_remove_at(
    w: &mut OSWorker,
    arr: Value,
    index: i64,
) -> Result<Value, usize> {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return Err(0);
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
        return Err(len);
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
    Ok(removed)
}

/// Lock-serialized insertion of `item` at `index` in `[-len, len]`, returning
/// the new length. Throws `baml.errors.InvalidArgument` if `index` is out of range.
pub unsafe fn array_insert(w: &mut OSWorker, arr: Value, item: Value, index: i64) -> i64 {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        OwnedValue::new(item).drop_with(&mut worker_drop_sink(w));
        w.throw_error(RtError::InvalidArgument("Array.insert: expected array"));
        return 0;
    }
    let mark = w.root_mark();
    let r_item = w.push_root(item);
    match unsafe { array_try_insert(w, arr, item, index) } {
        #[allow(clippy::cast_possible_wrap)]
        Ok(new_len) => {
            w.pop_roots_to(mark);
            new_len as i64
        }
        Err(len) => {
            let unconsumed = w.get_root(r_item);
            w.pop_roots_to(mark);
            OwnedValue::new(unconsumed).drop_with(&mut worker_drop_sink(w));
            w.throw_error(RtError::InvalidArgument(&format!(
                "Array.insert: index {index} out of range for length {len}"
            )));
            0
        }
    }
}

/// [`array_insert`] for an `arr` that is known to be an array. Returns the new
/// length, or the current one as an error if `index` is out of range.
pub unsafe fn array_try_insert(
    w: &mut OSWorker,
    arr: Value,
    item: Value,
    index: i64,
) -> Result<usize, usize> {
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
            return Err(len);
        };

        if len < cap {
            let v = OwnedValue::new(w.get_root(r_item)).store_into();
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
            return Ok(len + 1);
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
            return Err(cur_len);
        };

        if cur_len < cur_cap {
            let v = OwnedValue::new(w.get_root(r_item)).store_into();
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
            return Ok(cur_len + 1);
        }

        if cur_len < desired_cap {
            let prealloc_raw = value_as_raw_ptr(w.get_root(r_new_storage));
            let prealloc = unsafe {
                ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(
                    prealloc_raw.cast(),
                ))
            };
            let v = OwnedValue::new(w.get_root(r_item)).store_into();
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
            return Ok(cur_len + 1);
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
        OwnedValue::new(replace).drop_with(&mut worker_drop_sink(w));
        w.throw_error(RtError::InvalidArgument("Array.splice: expected array"));
        return;
    }
    if count < 0 {
        OwnedValue::new(replace).drop_with(&mut worker_drop_sink(w));
        w.throw_error(RtError::InvalidArgument(&format!(
            "Array.splice: negative count {count}"
        )));
        return;
    }
    let count_usize = usize::try_from(count).unwrap_or(usize::MAX);

    let mark = w.root_mark();
    let r_arr = w.push_root(arr);
    let r_replace = w.push_root(replace);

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
            let unconsumed = w.get_root(r_replace);
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            OwnedValue::new(unconsumed).drop_with(&mut worker_drop_sink(w));
            w.throw_error(RtError::InvalidArgument(&format!(
                "Array.splice: start {start} out of range for length {len}"
            )));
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
                    let elem = OwnedValue::new(w.get_root(r_elem)).store_into();
                    w.heap().store_slot(no_gc, &*data.add(pos + j), elem);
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
            let unconsumed = w.get_root(r_replace);
            unsafe { unlock_container(obj) };
            w.pop_roots_to(mark);
            OwnedValue::new(unconsumed).drop_with(&mut worker_drop_sink(w));
            w.throw_error(RtError::InvalidArgument(&format!(
                "Array.splice: start {start} out of range for length {cur_len}"
            )));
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
                    let elem = OwnedValue::new(w.get_root(r_elem)).store_into();
                    w.heap().store_slot(no_gc, &*dst.add(cur_pos + j), elem);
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

/// Returns `(K[], V[])`: every live key and every live value of `map` in
/// insertion order, from one consistent snapshot, so the key at an index is
/// the key of the value there.
pub unsafe fn map_entries(w: &mut OSWorker, map: Value) -> Value {
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let is_map = unsafe { value_layout(map) } == Some(ObjectLayout::Map);
    // Type objects never move.
    let [key_ty, value_ty] = if is_map {
        let object = value_as_raw_ptr(map).cast::<MapObject>();
        unsafe { [(*object).key_ty, (*object).value_ty] }
    } else {
        [w.sentinels().unknown_type; 2]
    };
    let entries = if is_map {
        unsafe { snapshot_map_entries_rooted(w, r_map) }
    } else {
        Vec::new()
    };
    let (keys, values): (Vec<Value>, Vec<Value>) = entries
        .into_iter()
        .map(|(key, value, _)| (key, value))
        .unzip();
    // Rooted before the keys' list is allocated.
    let r_values: Vec<usize> = values.into_iter().map(|value| w.push_root(value)).collect();

    let keys = w.alloc_array(key_ty, &keys);
    let r_keys =
        w.push_root(unsafe { Value::object(bex2_abi::TAG_OBJ_ARRAY, keys.cast::<Object>()) });
    let values: Vec<Value> = r_values.iter().map(|&root| w.get_root(root)).collect();
    let values = w.alloc_array(value_ty, &values);
    let r_values =
        w.push_root(unsafe { Value::object(bex2_abi::TAG_OBJ_ARRAY, values.cast::<Object>()) });

    let [keys_ty, values_ty] = [key_ty, value_ty].map(|ty| {
        let element = unsafe { ty.as_ref().ty.clone() };
        w.alloc_type(None, RealizedTy::List(Box::new(element)))
    });
    let entries = w.alloc_tuple_val(&[
        (keys_ty, w.get_root(r_keys)),
        (values_ty, w.get_root(r_values)),
    ]);
    w.pop_roots_to(mark);
    entries
}

enum MapEntryAtOutcome {
    Found(Value, Value, ThinPtr<TypeObject>, ThinPtr<TypeObject>),
    OutOfBounds,
    Retry,
}

unsafe fn map_entry_at_seqlock_attempt(map: *const MapObject, target: usize) -> MapEntryAtOutcome {
    let len =
        unsafe { (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) } as usize;
    let used = unsafe { (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Relaxed) }
        as usize;
    let (entries_ptr, _) = unsafe { snapshot_map_backing(map) };
    if target >= len {
        return MapEntryAtOutcome::OutOfBounds;
    }
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe {
        (&*entries_raw
            .add(bex2_abi::MAP_ENTRIES_CAPACITY_OFFSET)
            .cast::<AtomicU64>())
            .load(Ordering::Relaxed) as usize
    };
    if cap == 0 || used > cap || target >= used {
        return MapEntryAtOutcome::Retry;
    }
    let records = unsafe { map_entries_records_ptr(entries_raw) };
    let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };
    let key_ty = unsafe { (*map).key_ty };
    let val_ty = unsafe { (*map).value_ty };

    // O(1) fast path: no tombstones (`used == len`) -> live entry `target` is at slot `target`.
    if used == len {
        let h = unsafe { (&*hashes.add(target).cast::<AtomicU32>()).load(Ordering::Acquire) };
        if h == 0 {
            return MapEntryAtOutcome::Retry;
        }
        let rec = unsafe { &*records.add(target) };
        return MapEntryAtOutcome::Found(
            rec.key.get_relaxed(),
            rec.value.get_relaxed(),
            key_ty,
            val_ty,
        );
    }

    let mut seen = 0usize;
    for i in 0..used {
        let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
        if h != 0 {
            if seen == target {
                let rec = unsafe { &*records.add(i) };
                return MapEntryAtOutcome::Found(
                    rec.key.get_relaxed(),
                    rec.value.get_relaxed(),
                    key_ty,
                    val_ty,
                );
            }
            seen += 1;
        }
    }
    MapEntryAtOutcome::Retry
}

/// Returns the `index`-th live `(key, value)` pair as a typed 2-tuple (`(K, V)`),
/// or `Value::NULL` if `index` is negative or past the end.
///
/// Lock-free seqlock with an O(1) direct-index fast path when `used == len` (`NB-126`, `NB-41`).
pub unsafe fn map_entry_at(w: &mut OSWorker, map: Value, index: i64) -> Value {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) || index < 0 {
        return Value::NULL;
    }
    let Ok(target) = usize::try_from(index) else {
        return Value::NULL;
    };
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let mut spins: u32 = 0;

    let res = loop {
        let map_ptr = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        let flags_atom = unsafe { AtomicU8::from_ptr(map_ptr.cast::<u8>().add(1)) };
        let e1 = unsafe { (*map_ptr).epoch.load(Ordering::Acquire) };
        if (flags_atom.load(Ordering::Acquire) & ObjectHeaderFlags::LOCKED.bits()) != 0 {
            spins = spins.wrapping_add(1);
            if spins < 16 {
                std::hint::spin_loop();
            } else {
                w.poll_safepoint();
                std::thread::yield_now();
                spins = 0;
            }
            continue;
        }
        let attempt = unsafe { map_entry_at_seqlock_attempt(map_ptr, target) };
        fence(Ordering::SeqCst);
        let f2 = flags_atom.load(Ordering::Acquire);
        let e2 = unsafe { (*map_ptr).epoch.load(Ordering::Relaxed) };
        if (f2 & ObjectHeaderFlags::LOCKED.bits()) == 0 && e1 == e2 {
            match attempt {
                MapEntryAtOutcome::Found(k, v, key_ty, val_ty) => {
                    let kb = unsafe { mark_borrowed_value(k) };
                    let vb = unsafe { mark_borrowed_value(v) };
                    break w.alloc_tuple_val(&[(key_ty, kb), (val_ty, vb)]);
                }
                MapEntryAtOutcome::OutOfBounds => break Value::NULL,
                MapEntryAtOutcome::Retry => {}
            }
        }
        spins = spins.wrapping_add(1);
        if spins < 16 {
            std::hint::spin_loop();
        } else {
            w.poll_safepoint();
            std::thread::yield_now();
            spins = 0;
        }
    };

    w.pop_roots_to(mark);
    res
}

/// Fast-path `map_get_or_insert`; bails with [`NeedsResumable`] when `key` needs custom `Hash` or `Equals`.
pub(crate) unsafe fn map_get_or_insert_fast(
    w: &mut OSWorker,
    map: Value,
    key: Value,
    default: Value,
) -> Result<Value, NeedsResumable> {
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        let mut sink = worker_drop_sink(w);
        OwnedValue::new(key).drop_with(&mut sink);
        OwnedValue::new(default).drop_with(&mut sink);
        w.throw_panic(RtPanic::UserPanic(
            "TypeError: expected map for get_or_insert",
        ));
        return Ok(Value::NULL);
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let r_key = w.push_root(key);
    let r_default = w.push_root(default);

    let hash = match unsafe { hash_value_fast(w, w.get_root(r_key)) } {
        Ok(h) => h,
        Err(FastHashErr::NeedsResumable) => {
            w.pop_roots_to(mark);
            return Err(NeedsResumable);
        }
        Err(FastHashErr::Unhashable(err)) => {
            let k = OwnedValue::new(w.get_root(r_key));
            let d = OwnedValue::new(w.get_root(r_default));
            w.pop_roots_to(mark);
            {
                let mut sink = worker_drop_sink(w);
                k.drop_with(&mut sink);
                d.drop_with(&mut sink);
            }
            if !w.has_exception() {
                w.throw_panic(RtPanic::UserPanic(&err));
            }
            return Ok(Value::NULL);
        }
    };
    loop {
        let obj = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *(*obj).entries.as_ref().capacity() } as usize;
        if cap == 0 {
            unsafe { map_init_empty_locked(w, r_map, obj) };
            continue;
        }
        let cur_key = w.get_root(r_key);
        let probe_res = match unsafe { map_probe_locked(w, obj, cur_key, hash) } {
            Ok(res) => res,
            Err(NeedsResumable) => {
                unsafe { unlock_container(obj) };
                w.pop_roots_to(mark);
                return Err(NeedsResumable);
            }
        };
        let cur_default = w.get_root(r_default);
        match unsafe {
            map_finish_get_or_insert_locked(w, obj, cur_key, cur_default, hash, probe_res)
        } {
            Ok(val) => {
                w.pop_roots_to(mark);
                return Ok(val);
            }
            Err(Some(next_cap)) => {
                if !unsafe { map_rehash_locked(w, r_map, obj, next_cap) } {
                    let k = OwnedValue::new(w.get_root(r_key));
                    let d = OwnedValue::new(w.get_root(r_default));
                    w.pop_roots_to(mark);
                    let mut sink = worker_drop_sink(w);
                    k.drop_with(&mut sink);
                    d.drop_with(&mut sink);
                    return Ok(Value::NULL);
                }
            }
            Err(None) => {
                let k = OwnedValue::new(w.get_root(r_key));
                let d = OwnedValue::new(w.get_root(r_default));
                w.pop_roots_to(mark);
                let mut sink = worker_drop_sink(w);
                k.drop_with(&mut sink);
                d.drop_with(&mut sink);
                return Ok(Value::NULL);
            }
        }
    }
}

/// Returns the existing value for `key` if present, or inserts `(key, default)` (non-hooked sync path).
pub unsafe fn map_get_or_insert(w: &mut OSWorker, map: Value, key: Value, default: Value) -> Value {
    run_sync_map_op(
        w,
        crate::resumable::MapOpKind::GetOrInsert,
        map,
        key,
        default,
        |w, m, k, d| unsafe { map_get_or_insert_fast(w, m, k, d) },
    )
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
    let obj_ref = unsafe { &*obj };
    let slice = obj_ref.as_atomic_slice();
    if slice.len() > 1 {
        let mut owned = copy_atomic_bytes(slice);
        owned.sort_unstable();
        if unsafe { obj_ref.is_unique_locked() } {
            for (slot, byte) in slice.iter().zip(owned.iter().copied()) {
                slot.store(byte, Ordering::Release);
            }
        } else {
            let new_arc = ThinArc::<[u8]>::from(owned.as_slice());
            old_arc = unsafe { obj_ref.swap_arc_locked(new_arc) };
        }
    }
    unsafe { unlock_container(obj) };
    w.pop_roots_to(mark);
    if let Some(old) = old_arc {
        w.heap().retire_cow_bytes(old);
        if w.heap().should_collect_for_external() {
            w.collect_minor(0);
        } else {
            w.poll_safepoint();
        }
    }
}

pub unsafe fn bytes_take_all(w: &mut OSWorker, bytes_val: Value) -> Value {
    if unsafe { value_layout(bytes_val) } != Some(ObjectLayout::Bytes) {
        return w.alloc_bytes_val(&[]);
    }
    let mark = w.root_mark();
    let r_bytes = w.push_root(bytes_val);

    let obj = unsafe { lock_container_rooted::<BytesObject>(w, r_bytes) };
    let old_arc = unsafe { (*obj).take_arc_locked() };
    unsafe { unlock_container(obj) };
    w.pop_roots_to(mark);

    if let Some(old) = old_arc {
        let taken_arc = old.clone();
        w.heap().retire_cow_bytes(old);
        w.alloc_bytes_arc_val(taken_arc)
    } else {
        w.alloc_bytes_val(&[])
    }
}

/// Moving-GC-sound O(1) amortized visited map for [`deep_copy`] (`NB-126`):
/// zero-alloc linear scan for `<= 16` objects, then promotes to an epoch-tagged
/// `HashMap<u64, usize>` rebuilt from GC-rooted `pairs` if `Heap::gc_epoch()` advances.
struct DeepCopyVisited {
    pairs: Vec<(usize, usize)>,
    index: Option<std::collections::HashMap<u64, usize>>,
    index_epoch: u64,
}

impl DeepCopyVisited {
    const LINEAR_LIMIT: usize = 16;

    fn new(epoch: u64) -> Self {
        Self {
            pairs: Vec::new(),
            index: None,
            index_epoch: epoch,
        }
    }

    fn ensure_fresh_index(&mut self, w: &OSWorker) -> &mut std::collections::HashMap<u64, usize> {
        let cur_epoch = w.heap().gc_epoch();
        let needs_rebuild = self.index.is_none() || cur_epoch != self.index_epoch;
        let map = self
            .index
            .get_or_insert_with(|| std::collections::HashMap::with_capacity(self.pairs.len() * 2));
        if needs_rebuild {
            map.clear();
            for &(r_src, r_dst) in &self.pairs {
                let src = w.get_root(r_src);
                if src.is_object() {
                    map.insert(value_raw_payload(src), r_dst);
                }
            }
            self.index_epoch = cur_epoch;
        }
        map
    }

    fn find(&mut self, w: &OSWorker, val: Value) -> Option<Value> {
        let pay = value_raw_payload(val);
        if self.index.is_none() {
            return self.pairs.iter().find_map(|&(r_src, r_dst)| {
                let src = w.get_root(r_src);
                (src.is_object() && value_raw_payload(src) == pay).then(|| w.get_root(r_dst))
            });
        }
        self.ensure_fresh_index(w)
            .get(&pay)
            .copied()
            .map(|r_dst| w.get_root(r_dst))
    }

    fn insert(&mut self, w: &OSWorker, r_src: usize, r_dst: usize) {
        self.pairs.push((r_src, r_dst));
        if self.index.is_none() && self.pairs.len() <= Self::LINEAR_LIMIT {
            return;
        }
        let map = self.ensure_fresh_index(w);
        let src = w.get_root(r_src);
        if src.is_object() {
            map.insert(value_raw_payload(src), r_dst);
        }
    }
}

enum DeepCopyFrame {
    Array {
        r_src: usize,
        r_dst: usize,
        idx: usize,
    },
    Map {
        r_src: usize,
        r_dst: usize,
        pairs: Option<Vec<(usize, usize, u32)>>,
        idx: usize,
        r_pending_k: usize,
        r_pending_v: usize,
        pending_hash: u32,
        has_pending: bool,
    },
    Instance {
        r_src: usize,
        r_dst: usize,
        type_args: usize,
        field_idx: usize,
        field_count: usize,
    },
    Tuple {
        r_src: usize,
        r_dst: usize,
        idx: usize,
        len: usize,
    },
}

struct DeepCopyState {
    visited: DeepCopyVisited,
    worklist: Vec<DeepCopyFrame>,
    /// Root slots of every newly created `MapObject` in pre-order (outer before inner).
    copied_maps: Vec<usize>,
    /// Root slots of cloned identity-hashed `RustInstance`s (new `identity_id` invalidates
    /// stored hashes only for map keys that can reach one of these objects).
    cloned_identity_roots: Vec<usize>,
}

/// Object addresses [`key_reaches_cloned_identity`] compares against, shared by
/// every map of one [`deep_copy`] and rebuilt when a GC may have moved objects.
#[derive(Default)]
struct ClonedIdentityIndex {
    /// Heap epoch the sets were built at; `None` before the first build.
    epoch: Option<u64>,
    /// The cloned identity-hashed `RustInstance`s.
    cloned: std::collections::HashSet<u64>,
    /// Objects already known not to reach any of them.
    clean: std::collections::HashSet<u64>,
}

impl ClonedIdentityIndex {
    fn ensure_fresh(&mut self, w: &OSWorker, cloned_identity_roots: &[usize]) {
        let epoch = Some(w.heap().gc_epoch());
        if self.epoch == epoch {
            return;
        }
        self.cloned = cloned_identity_roots
            .iter()
            .map(|&r| value_raw_payload(w.get_root(r)))
            .collect();
        self.clean.clear();
        self.epoch = epoch;
    }
}

/// Deep-copies `val`, cloning nested `Array`, `Map`, `Instance`, `Tuple`, and
/// `Bytes` objects iteratively (O(1) Rust stack, safe at depth 10,000+) while
/// preserving sharing, cycles, generational write barriers, and GC soundness.
pub unsafe fn deep_copy(w: &mut OSWorker, val: Value) -> Value {
    let mark = w.root_mark();
    let mut state = DeepCopyState {
        visited: DeepCopyVisited::new(w.heap().gc_epoch()),
        worklist: Vec::new(),
        copied_maps: Vec::new(),
        cloned_identity_roots: Vec::new(),
    };
    let root_cloned = unsafe { deep_copy_shallow(w, val, &mut state) };
    let r_res = w.push_root(root_cloned);
    unsafe { deep_copy_drain(w, &mut state) };
    if !state.cloned_identity_roots.is_empty() && !state.copied_maps.is_empty() {
        // Rehash copied maps in reverse pre-order (inner before outer) now that all
        // composite keys are populated, touching only keys that reach a cloned identity.
        let mut identities = ClonedIdentityIndex::default();
        for &r_map in state.copied_maps.iter().rev() {
            let roots = &state.cloned_identity_roots;
            if !unsafe { deep_copy_rehash_map(w, r_map, roots, &mut identities) } {
                w.pop_roots_to(mark);
                return Value::NULL;
            }
        }
    }
    let res = w.get_root(r_res).without_borrowed();
    w.pop_roots_to(mark);
    res
}

/// Shallow-clones `val` (allocating an empty container shell and pushing a
/// [`DeepCopyFrame`] onto `state.worklist` for its children) or returns an existing
/// visited clone / shared leaf immediately.
unsafe fn deep_copy_shallow(w: &mut OSWorker, val: Value, state: &mut DeepCopyState) -> Value {
    let val = val.without_borrowed();
    let layout = unsafe { value_layout(val) };
    if matches!(
        layout,
        Some(
            ObjectLayout::Array
                | ObjectLayout::Map
                | ObjectLayout::Instance
                | ObjectLayout::Tuple
                | ObjectLayout::Bytes
                | ObjectLayout::RustInstance
                | ObjectLayout::Closure
        )
    ) && let Some(existing) = state.visited.find(w, val)
    {
        return existing.without_borrowed();
    }

    match layout {
        Some(ObjectLayout::Array) => {
            let r_src = w.push_root(val);
            let obj = value_as_raw_ptr(val).cast::<ArrayObject>();
            let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
            let dst = w.alloc_array_val(len, unsafe { (*obj).ty });
            let r_dst = w.push_root(dst);
            state.visited.insert(w, r_src, r_dst);
            state.worklist.push(DeepCopyFrame::Array {
                r_src,
                r_dst,
                idx: 0,
            });
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Map) => {
            let r_src = w.push_root(val);
            let obj = value_as_raw_ptr(val).cast::<MapObject>();
            let len =
                unsafe { (&*(&raw const (*obj).len).cast::<AtomicU32>()).load(Ordering::Acquire) }
                    as usize;
            let dst = w.alloc_map_val(len, unsafe { (*obj).key_ty }, unsafe { (*obj).value_ty });
            let r_dst = w.push_root(dst);
            state.visited.insert(w, r_src, r_dst);
            state.copied_maps.push(r_dst);
            let r_pending_k = w.push_root(Value::NULL);
            let r_pending_v = w.push_root(Value::NULL);
            state.worklist.push(DeepCopyFrame::Map {
                r_src,
                r_dst,
                pairs: None,
                idx: 0,
                r_pending_k,
                r_pending_v,
                pending_hash: 0,
                has_pending: false,
            });
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Instance) => {
            let r_src = w.push_root(val);
            let inst = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let cls = unsafe { *inst.as_ref().class() };
            let (type_args, field_count) = unsafe {
                let r = cls.as_ref();
                (usize::from(*r.type_args()), usize::from(*r.field_count()))
            };
            let dst = unsafe { w.alloc_instance_val(cls) };
            let r_dst = w.push_root(dst);
            state.visited.insert(w, r_src, r_dst);

            let src_slots = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_src))) };
            let dst_slots = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_dst))) };
            let no_gc = w.no_gc();
            for i in 0..type_args {
                unsafe {
                    w.heap().store_slot(
                        no_gc,
                        &*dst_slots.add(i),
                        (*src_slots.add(i)).get_relaxed().without_borrowed(),
                    );
                }
            }
            if field_count > 0 {
                state.worklist.push(DeepCopyFrame::Instance {
                    r_src,
                    r_dst,
                    type_args,
                    field_idx: 0,
                    field_count,
                });
            }
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Tuple) => {
            let r_src = w.push_root(val);
            let tup = unsafe {
                ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let src_slots = unsafe { tuple_data_ptr(value_as_raw_ptr(val)) };
            let placeholders: Vec<(ThinPtr<TypeObject>, Value)> = (0..len)
                .map(|i| (unsafe { (*src_slots.add(i)).ty }, Value::NULL))
                .collect();
            let dst = w.alloc_tuple_val(&placeholders);
            let r_dst = w.push_root(dst);
            state.visited.insert(w, r_src, r_dst);
            if len > 0 {
                state.worklist.push(DeepCopyFrame::Tuple {
                    r_src,
                    r_dst,
                    idx: 0,
                    len,
                });
            }
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Bytes) => {
            let r_src = w.push_root(val);
            let owned = copy_atomic_bytes(unsafe { read_bytes_slice(val).unwrap_or(&[]) });
            let dst = w.alloc_bytes_val(&owned);
            let r_dst = w.push_root(dst);
            state.visited.insert(w, r_src, r_dst);
            w.get_root(r_dst)
        }
        Some(ObjectLayout::RustInstance) => {
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<bex2_heap_types::RustInstanceObject>::from_addr(NonNull::new_unchecked(
                    raw.cast(),
                ))
            };
            let payload = unsafe { ri.as_ref().payload() };
            let Some(vtable) = payload.vtable() else {
                return val;
            };
            let Some(clone_fn) = vtable.clone_fn else {
                return val;
            };
            let r_src = w.push_root(val);
            let cls = unsafe { *ri.as_ref().class() };
            let type_args: Vec<ThinPtr<TypeObject>> = unsafe { ri.as_ref().slots().to_vec() };
            let cloned_data = unsafe { clone_fn(payload.data().cast_const()) };
            let new_payload =
                unsafe { bex2_heap_types::RustInstanceData::new(cloned_data, Some(vtable)) };
            let dst_ri = unsafe { w.alloc_rust_instance(cls, new_payload, &type_args) };
            let dst = unsafe { bex2_heap::rust_instance_to_value(dst_ri) };
            let r_dst = w.push_root(dst);
            state.visited.insert(w, r_src, r_dst);
            if vtable.hash_fn.is_none()
                && !unsafe {
                    has_custom_structural_hook(w, cls.as_ref(), w.get_root(r_dst), HookKind::Hash)
                }
            {
                state.cloned_identity_roots.push(r_dst);
            }
            w.get_root(r_dst)
        }
        Some(ObjectLayout::Closure) => {
            let r_src = w.push_root(val);
            let cl = unsafe {
                ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let cl_ref = unsafe { cl.as_ref() };
            let (raw_fn, entry, clo_layout) =
                (*cl_ref.function(), *cl_ref.entry(), *cl_ref.layout());
            let func_ref = unsafe { raw_fn.as_ref() };
            let total_ta = usize::try_from(func_ref.type_args.len()).unwrap_or(0);
            let cap_count = func_ref.capture_count as usize;
            let captures = cl_ref.captures();
            let ta_ptrs: Vec<ThinPtr<TypeObject>> = captures
                .iter()
                .take(total_ta)
                .map(|c| unsafe { c.generic })
                .collect();
            let cell_ptrs: Vec<ThinPtr<CellObject>> = captures
                .iter()
                .skip(total_ta)
                .take(cap_count)
                .map(|c| unsafe { c.cell })
                .collect();
            let dst_clo = unsafe {
                w.alloc_closure_with_entry(clo_layout, entry, raw_fn, &ta_ptrs, &cell_ptrs)
            };
            let dst =
                unsafe { Value::object(bex2_abi::TAG_OBJ_FUNCTION, dst_clo.cast::<Object>()) };
            let r_dst = w.push_root(dst);
            state.visited.insert(w, r_src, r_dst);
            state.cloned_identity_roots.push(r_dst);
            w.get_root(r_dst)
        }
        // Primitives, immutable strings/bigints/enums/types, futures, and
        // non-cloneable native `rust class` handles are shared directly.
        _ => val,
    }
}

/// Drains `state.worklist` iteratively in LIFO DFS order using O(1) Rust stack space.
unsafe fn deep_copy_drain(w: &mut OSWorker, state: &mut DeepCopyState) {
    while !state.worklist.is_empty() {
        let top_idx = state.worklist.len() - 1;
        match &mut state.worklist[top_idx] {
            DeepCopyFrame::Array { r_src, r_dst, idx } => {
                let (r_src, r_dst, i) = (*r_src, *r_dst, *idx);
                let cur_src = value_as_raw_ptr(w.get_root(r_src)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_src) };
                if i >= cur_len {
                    state.worklist.pop();
                    continue;
                }
                *idx = i + 1;
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                let cloned_elem = unsafe { deep_copy_shallow(w, elem, state) };
                unsafe { array_push(w, w.get_root(r_dst), cloned_elem) };
            }
            DeepCopyFrame::Map {
                r_src,
                r_dst,
                pairs,
                idx,
                r_pending_k,
                r_pending_v,
                pending_hash,
                has_pending,
            } => {
                let (r_src, r_dst, r_pk, r_pv) = (*r_src, *r_dst, *r_pending_k, *r_pending_v);
                if pairs.is_none() {
                    let raw_pairs = unsafe { snapshot_map_entries_rooted(w, r_src) };
                    *pairs = Some(
                        raw_pairs
                            .into_iter()
                            .map(|(k, v, h)| (w.push_root(k), w.push_root(v), h))
                            .collect(),
                    );
                }

                if *has_pending {
                    *has_pending = false;
                    let h = *pending_hash;
                    unsafe { map_insert_unique_with_hash(w, r_dst, r_pk, r_pv, h) };
                    w.set_root(r_pk, Value::NULL);
                    w.set_root(r_pv, Value::NULL);
                    continue;
                }

                let Some((rk, rv, h)) = pairs.as_ref().and_then(|p| p.get(*idx).copied()) else {
                    state.worklist.pop();
                    continue;
                };
                *idx += 1;
                *pending_hash = h;
                *has_pending = true;

                let ck = unsafe { deep_copy_shallow(w, w.get_root(rk), state) };
                w.set_root(r_pk, ck);
                let cv = unsafe { deep_copy_shallow(w, w.get_root(rv), state) };
                w.set_root(r_pv, cv);
            }
            DeepCopyFrame::Instance {
                r_src,
                r_dst,
                type_args,
                field_idx,
                field_count,
            } => {
                if *field_idx >= *field_count {
                    state.worklist.pop();
                    continue;
                }
                let (r_src, r_dst, type_args, i) = (*r_src, *r_dst, *type_args, *field_idx);
                *field_idx = i + 1;
                let field_val = unsafe {
                    (*instance_slots_ptr(value_as_raw_ptr(w.get_root(r_src))).add(type_args + i))
                        .get_relaxed()
                };
                let cloned_field = unsafe { deep_copy_shallow(w, field_val, state) };
                let dst_slot = unsafe {
                    &*instance_slots_ptr(value_as_raw_ptr(w.get_root(r_dst))).add(type_args + i)
                };
                w.heap().store_slot(w.no_gc(), dst_slot, cloned_field);
            }
            DeepCopyFrame::Tuple {
                r_src,
                r_dst,
                idx,
                len,
            } => {
                if *idx >= *len {
                    state.worklist.pop();
                    continue;
                }
                let (r_src, r_dst, i) = (*r_src, *r_dst, *idx);
                *idx = i + 1;
                let elem =
                    unsafe { (*tuple_data_ptr(value_as_raw_ptr(w.get_root(r_src))).add(i)).value };
                let cloned_elem = unsafe { deep_copy_shallow(w, elem, state) };
                // Reload `slot_ty` freshly from the rooted source tuple AFTER cloning the
                // element (`NB-08`) and write through the barriered `store_tuple_slot` (`NB-07`).
                let fresh_slot_ty =
                    unsafe { (*tuple_data_ptr(value_as_raw_ptr(w.get_root(r_src))).add(i)).ty };
                let dst_slot =
                    unsafe { &mut *tuple_data_ptr(value_as_raw_ptr(w.get_root(r_dst))).add(i) };
                w.heap()
                    .store_tuple_slot(w.no_gc(), dst_slot, fresh_slot_ty, cloned_elem);
            }
        }
    }
}

/// Returns `true` iff the freshly copied object graph rooted at `root` can
/// structurally hash any cloned identity-hashed object (`RustInstance` without
/// `hash_fn`, or `Closure`) in `identities`.
/// Stops at `Instance`s with custom `Hash` hooks (whose fields are not structural hash
/// inputs), visits each unique object at most once, and performs zero GC allocations.
fn key_reaches_cloned_identity(
    w: &OSWorker,
    root: Value,
    identities: &mut ClonedIdentityIndex,
) -> bool {
    if !root.is_object() {
        return false;
    }
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![root];
    let mut map_buf = Vec::new();
    while let Some(v) = stack.pop() {
        if !v.is_object() {
            continue;
        }
        let pay = value_raw_payload(v);
        if identities.cloned.contains(&pay) {
            return true;
        }
        if identities.clean.contains(&pay) || !visited.insert(pay) {
            continue;
        }
        match unsafe { value_layout(v) } {
            Some(ObjectLayout::Array) => {
                let arr = value_as_raw_ptr(v).cast::<ArrayObject>();
                let (len, st) = unsafe { snapshot_array_len_and_storage(arr) };
                if len > 0 {
                    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                    for i in 0..len {
                        stack.push(unsafe { (*data.add(i)).get_relaxed() });
                    }
                }
            }
            Some(ObjectLayout::Tuple) => {
                let raw = value_as_raw_ptr(v);
                let tup = unsafe {
                    ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let len = unsafe { *tup.as_ref().len() } as usize;
                let slots = unsafe { tuple_data_ptr(raw) };
                for i in 0..len {
                    stack.push(unsafe { (*slots.add(i)).value });
                }
            }
            Some(ObjectLayout::Instance) => {
                let raw = value_as_raw_ptr(v);
                let inst = unsafe {
                    ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let cls_ref = unsafe { (*inst.as_ref().class()).as_ref() };
                if unsafe { has_custom_structural_hook(w, cls_ref, v, HookKind::Hash) } {
                    continue;
                }
                let type_args = usize::from(*cls_ref.type_args());
                let field_count = usize::from(*cls_ref.field_count());
                let slots = unsafe { instance_slots_ptr(raw) };
                for i in 0..field_count {
                    stack.push(unsafe { (*slots.add(type_args + i)).get_relaxed() });
                }
            }
            Some(ObjectLayout::Map) => {
                let map_ptr = value_as_raw_ptr(v).cast::<MapObject>();
                unsafe { MapObject::copy_entries(map_ptr, &mut map_buf) };
                for &(mk, mv, _) in &map_buf {
                    stack.push(mk);
                    stack.push(mv);
                }
            }
            Some(ObjectLayout::BoundMethod) => {
                let raw = value_as_raw_ptr(v);
                let bm = unsafe {
                    ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                stack.push(unsafe { *bm.as_ref().receiver() });
            }
            _ => {}
        }
    }
    identities.clean.extend(visited);
    false
}

/// Recomputes key hashes and rebuilds `r_map`'s hash table only for keys that can
/// reach a cloned identity-hashed `RustInstance`. Returns `false` if a BAML panic
/// was raised (e.g. an affected composite key also requires a custom `Hash` hook).
unsafe fn deep_copy_rehash_map(
    w: &mut OSWorker,
    r_map: usize,
    cloned_identity_roots: &[usize],
    identities: &mut ClonedIdentityIndex,
) -> bool {
    let mark = w.root_mark();
    let raw_pairs = unsafe { snapshot_map_entries_rooted(w, r_map) };
    if raw_pairs.is_empty() {
        return true;
    }

    // Zero-GC reachability pass: skip unaffected keys (e.g. shared-child DAGs) entirely.
    // Taking the snapshot above can collect, so the addresses are checked here.
    identities.ensure_fresh(w, cloned_identity_roots);
    let mut affected = Vec::with_capacity(raw_pairs.len());
    let mut any_affected = false;
    for &(k, _, _) in &raw_pairs {
        let hit = key_reaches_cloned_identity(w, k, identities);
        any_affected |= hit;
        affected.push(hit);
    }
    if !any_affected {
        return true;
    }

    let mut rooted: Vec<(usize, usize, u32)> = Vec::with_capacity(raw_pairs.len());
    for (k, v, old_h) in raw_pairs {
        rooted.push((w.push_root(k), w.push_root(v), old_h));
    }
    let mut any_changed = false;
    for (idx, (r_k, _, h)) in rooted.iter_mut().enumerate() {
        if !affected[idx] {
            continue;
        }
        let k = w.get_root(*r_k);
        let rehashed = match unsafe { hash_value_fast(w, k) } {
            Ok(nh) => Ok(nh),
            Err(FastHashErr::NeedsResumable) => {
                crate::resumable::hash_value_sync_fallback(w, w.get_root(*r_k))
            }
            Err(FastHashErr::Unhashable(msg)) => {
                Err(crate::resumable::SyncHashErr::Unhashable(msg))
            }
        };
        let new_h = match rehashed {
            Ok(nh) => nh,
            Err(err) => {
                if !w.has_exception() {
                    let msg = match &err {
                        crate::resumable::SyncHashErr::NeedsHook => {
                            "deep_copy cannot rehash map key combining custom Hash hook with cloned Rust instance"
                        }
                        crate::resumable::SyncHashErr::Unhashable(m) => m.as_str(),
                    };
                    w.throw_panic(RtPanic::UserPanic(msg));
                }
                w.pop_roots_to(mark);
                return false;
            }
        };
        if new_h != *h {
            *h = new_h;
            any_changed = true;
        }
    }
    if !any_changed {
        w.pop_roots_to(mark);
        return true;
    }

    let len = rooted.len();
    let cap = len.max(1);
    let new_entries = w.alloc_map_entries(cap);
    let r_entries =
        w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_entries.cast::<Object>()) });
    let r_index = if cap > SMALL_MAP_MAX_CAP {
        let new_index = w.alloc_map_index((cap * 2).next_power_of_two());
        Some(w.push_root(unsafe { Value::object(TAG_OBJ_GENERIC, new_index.cast::<Object>()) }))
    } else {
        None
    };

    let map = unsafe { lock_container_rooted::<MapObject>(w, r_map) };
    let ne_raw = value_as_raw_ptr(w.get_root(r_entries));
    let ne =
        unsafe { ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(ne_raw.cast())) };
    let ni = r_index.map(|ri| {
        let ni_raw = value_as_raw_ptr(w.get_root(ri));
        unsafe { ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(ni_raw.cast())) }
    });

    let no_gc = w.no_gc();
    unsafe {
        let dst_raw = ne.addr().as_ptr().cast::<u8>();
        let dst_records = map_entries_records_ptr(dst_raw);
        let dst_hashes = map_entries_hashes_ptr_raw(dst_raw, cap);
        let (dst_slots_opt, mask_usize) = match ni {
            Some(idx_ptr) => {
                let idx_raw = idx_ptr.addr().as_ptr().cast::<u8>();
                #[allow(clippy::cast_possible_truncation)]
                let slot_count = *idx_ptr.as_ref().slot_count() as usize;
                (Some(map_index_slots_ptr(idx_raw)), slot_count - 1)
            }
            None => (None, 0),
        };

        for (idx, &(r_k, r_v, h)) in rooted.iter().enumerate() {
            let k = w.get_root(r_k);
            let v = w.get_root(r_v);
            let dst_rec = &*dst_records.add(idx);
            w.heap().store_slot(no_gc, &dst_rec.key, k);
            w.heap().store_slot(no_gc, &dst_rec.value, v);
            *dst_hashes.add(idx) = h;
            if let Some(dst_slots) = dst_slots_opt {
                let mut b = (h as usize) & mask_usize;
                while *dst_slots.add(b) != MAP_SLOT_EMPTY {
                    b = (b + 1) & mask_usize;
                }
                let rec_u32 = u32::try_from(idx).expect("map entry count exceeds u32");
                *dst_slots.add(b) = pack_map_slot(h, rec_u32);
            }
        }

        publish_map_backing(w, map, ne, ni);
        #[allow(clippy::cast_possible_truncation)]
        let mask_u32 = mask_usize as u32;
        let len_u32 = u32::try_from(len).expect("map entry count fits in u32");
        (&*(&raw const (*map).mask).cast::<AtomicU32>()).store(mask_u32, Ordering::Release);
        (&*(&raw const (*map).used).cast::<AtomicU32>()).store(len_u32, Ordering::Release);
        (&*(&raw const (*map).len).cast::<AtomicU32>()).store(len_u32, Ordering::Release);
        unlock_container(map);
    }
    w.pop_roots_to(mark);
    true
}

/// Allocates an empty array with capacity for `len` elements and element type `elem_ty` into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_with_capacity(
    worker: *mut OSWorker,
    len: i64,
    elem_ty: *const u8,
    out: *mut Value,
) {
    let elem_ty = unsafe { ThinPtr::<TypeObject>::from_raw_addr(elem_ty) };
    let w = unsafe { &mut *worker };
    let ty = elem_ty.unwrap_or_else(|| w.sentinels().unknown_type);
    let res = unsafe { array_with_capacity(w, len, ty) };
    unsafe { write_out(out, res) };
}

/// Allocates an array of `len` copies of `val` with element type `elem_ty` into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_filled(
    worker: *mut OSWorker,
    len: i64,
    val_hdr: u64,
    val_pay: u64,
    elem_ty: *const u8,
    out: *mut Value,
) {
    let elem_ty = unsafe { ThinPtr::<TypeObject>::from_raw_addr(elem_ty) };
    let w = unsafe { &mut *worker };
    let ty = elem_ty.unwrap_or_else(|| w.sentinels().unknown_type);
    let res = unsafe { array_filled(w, len, value_from_parts(val_hdr, val_pay), ty) };
    unsafe { write_out(out, res) };
}

/// Removes and returns the element at `index` (or `null` if OOB) into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_remove_at(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    index: i64,
    out: *mut Value,
) {
    let res = unsafe { array_remove_at(&mut *worker, value_from_parts(arr_hdr, arr_pay), index) };
    unsafe { write_out(out, res) };
}

/// Inserts `item` at `index` in `arr`, returning the new length (or throwing
/// `baml.errors.InvalidArgument` if `index` is out of range).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_insert(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    item_hdr: u64,
    item_pay: u64,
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
    arr_hdr: u64,
    arr_pay: u64,
    start: i64,
    count: i64,
    replace_hdr: u64,
    replace_pay: u64,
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
pub unsafe extern "C" fn baml_rt_map_clear(worker: *mut OSWorker, map_hdr: u64, map_pay: u64) {
    unsafe { map_clear(&mut *worker, value_from_parts(map_hdr, map_pay)) };
}

/// Fast non-resumable hash for hook-free primitive keys (`string`, `int`, `bool`, `null`).
/// Matches [`hash_value_depth_fast`] bit-for-bit.
#[inline]
fn hash_prim_key(val: Value) -> u32 {
    if let Some(i) = val.as_int() {
        return fold_hash_u32(splitmix64(i.cast_unsigned()));
    }
    if let Some(b) = val.as_boolean() {
        return fold_hash_u32(if b {
            0x9e37_79b9_7f4a_7c15
        } else {
            0xbf58_476d_1ce4_e5b9
        });
    }
    if val.is_null() {
        return fold_hash_u32(0x517c_c1b7_2722_0a95);
    }
    unsafe { string_hash_u32(val) }
}

/// Fast equality for hook-free primitive keys (`string`, `int`, `bool`, `null`).
#[inline]
fn eq_prim_key(a: Value, b: Value) -> bool {
    if a.without_borrowed().to_words() == b.without_borrowed().to_words() {
        return true;
    }
    if let (Some(sa), Some(sb)) = (unsafe { read_str(a) }, unsafe { read_str(b) }) {
        return sa == sb;
    }
    false
}

enum PrimProbe {
    Found(Value),
    NotFound,
    Retry,
}

/// Zero-cost concurrency primitives for primitive-key map fast paths:
/// - On `wasm32` (single-threaded): plain loads/stores and a no-op write guard.
/// - On native (multi-threaded): `Acquire`/`Release` atomics, seqlock validation,
///   and an RAII [`MapWriteGuard`] that unlocks on drop if the fast path bails.
#[cfg(target_family = "wasm")]
mod map_sync {
    use std::sync::atomic::Ordering;

    use bex2_abi::{OSWorker, value_as_raw_ptr};
    use bex2_heap_types::{MapEntriesObject, MapIndexObject, MapObject, ThinPtr, Value};

    use super::{PrimLookupOutcome, PrimProbe, map_probe_prim_once};

    #[inline]
    pub(super) unsafe fn snapshot_header(
        map_ptr: *mut MapObject,
    ) -> (
        ThinPtr<MapEntriesObject>,
        Option<ThinPtr<MapIndexObject>>,
        usize,
        usize,
    ) {
        let ep = unsafe { (*map_ptr).entries };
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe { *ep.as_ref().capacity() } as usize;
        (
            ep,
            unsafe { (*map_ptr).index },
            unsafe { (*map_ptr).used } as usize,
            cap,
        )
    }

    #[inline]
    pub(super) unsafe fn snapshot_index_bounds(
        map_ptr: *mut MapObject,
        idx_ptr: ThinPtr<MapIndexObject>,
    ) -> (usize, usize) {
        #[allow(clippy::cast_possible_truncation)]
        let sc = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
        (unsafe { (*map_ptr).mask } as usize, sc)
    }

    #[inline]
    pub(super) unsafe fn load_slot(ptr: *const u64) -> u64 {
        unsafe { *ptr }
    }

    #[inline]
    pub(super) unsafe fn load_hash(ptr: *const u32) -> u32 {
        unsafe { *ptr }
    }

    #[inline]
    pub(super) unsafe fn store_hash(ptr: *mut u32, hash: u32) {
        unsafe { *ptr = hash };
    }

    #[inline]
    pub(super) unsafe fn publish_slot(ptr: *mut u64, slot: u64) {
        unsafe { *ptr = slot };
    }

    #[inline]
    pub(super) unsafe fn store_used_and_len(obj: *mut MapObject, used: u32, len: u32) {
        unsafe {
            (*obj).used = used;
            (*obj).len = len;
        }
    }

    #[inline]
    pub(super) unsafe fn lookup_prim(
        _worker: &mut OSWorker,
        map: Value,
        key: Value,
        hash: u32,
    ) -> PrimLookupOutcome {
        let map_ptr = value_as_raw_ptr(map).cast::<MapObject>();
        match unsafe { map_probe_prim_once(map_ptr, key, hash) } {
            PrimProbe::Found(v) => PrimLookupOutcome::Found(v),
            PrimProbe::NotFound | PrimProbe::Retry => PrimLookupOutcome::Missing(key),
        }
    }

    pub(super) struct MapWriteGuard {
        obj: *mut MapObject,
    }

    impl MapWriteGuard {
        #[inline]
        #[allow(clippy::unnecessary_wraps)]
        pub(super) unsafe fn try_lock(raw: *mut u8) -> Option<Self> {
            Some(Self {
                obj: raw.cast::<MapObject>(),
            })
        }

        #[inline]
        pub(super) fn obj(&self) -> *mut MapObject {
            self.obj
        }

        #[inline]
        pub(super) fn commit(self) {
            unsafe {
                (*self.obj).epoch.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod map_sync {
    use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering, fence};

    use bex2_abi::{OSWorker, value_as_raw_ptr};
    use bex2_heap_types::{
        MapEntriesObject, MapIndexObject, MapObject, ObjectHeaderFlags, ThinPtr, Value,
    };

    use super::{
        PrimLookupOutcome, PrimProbe, map_probe_prim_once, snapshot_map_backing, try_lock_object,
        unlock_container, unlock_map_bump_version,
    };

    #[inline]
    pub(super) unsafe fn snapshot_header(
        map_ptr: *mut MapObject,
    ) -> (
        ThinPtr<MapEntriesObject>,
        Option<ThinPtr<MapIndexObject>>,
        usize,
        usize,
    ) {
        let u =
            unsafe { (&*(&raw const (*map_ptr).used).cast::<AtomicU32>()).load(Ordering::Relaxed) }
                as usize;
        let (ep, idx_opt) = unsafe { snapshot_map_backing(map_ptr) };
        let ep_raw = ep.addr().as_ptr().cast::<u8>();
        #[allow(clippy::cast_possible_truncation)]
        let cap = unsafe {
            (&*ep_raw
                .add(bex2_abi::MAP_ENTRIES_CAPACITY_OFFSET)
                .cast::<AtomicU64>())
                .load(Ordering::Relaxed) as usize
        };
        (ep, idx_opt, u, cap)
    }

    #[inline]
    pub(super) unsafe fn snapshot_index_bounds(
        map_ptr: *mut MapObject,
        idx_ptr: ThinPtr<MapIndexObject>,
    ) -> (usize, usize) {
        let m =
            unsafe { (&*(&raw const (*map_ptr).mask).cast::<AtomicU32>()).load(Ordering::Relaxed) }
                as usize;
        let idx_raw = idx_ptr.addr().as_ptr().cast::<u8>();
        #[allow(clippy::cast_possible_truncation)]
        let sc = unsafe {
            (&*idx_raw
                .add(bex2_abi::MAP_INDEX_SLOT_COUNT_OFFSET)
                .cast::<AtomicU64>())
                .load(Ordering::Relaxed) as usize
        };
        (m, sc)
    }

    #[inline]
    pub(super) unsafe fn load_slot(ptr: *const u64) -> u64 {
        unsafe { (&*ptr.cast::<AtomicU64>()).load(Ordering::Acquire) }
    }

    #[inline]
    pub(super) unsafe fn load_hash(ptr: *const u32) -> u32 {
        unsafe { (&*ptr.cast::<AtomicU32>()).load(Ordering::Acquire) }
    }

    #[inline]
    pub(super) unsafe fn store_hash(ptr: *mut u32, hash: u32) {
        unsafe { (&*ptr.cast::<AtomicU32>()).store(hash, Ordering::Release) };
    }

    #[inline]
    pub(super) unsafe fn publish_slot(ptr: *mut u64, slot: u64) {
        fence(Ordering::Release);
        unsafe { (&*ptr.cast::<AtomicU64>()).store(slot, Ordering::Release) };
    }

    #[inline]
    pub(super) unsafe fn store_used_and_len(obj: *mut MapObject, used: u32, len: u32) {
        unsafe {
            (&*(&raw const (*obj).used).cast::<AtomicU32>()).store(used, Ordering::Release);
            (&*(&raw const (*obj).len).cast::<AtomicU32>()).store(len, Ordering::Release);
        }
    }

    #[inline]
    pub(super) unsafe fn lookup_prim(
        worker: &mut OSWorker,
        map: Value,
        key: Value,
        hash: u32,
    ) -> PrimLookupOutcome {
        let map_ptr = value_as_raw_ptr(map).cast::<MapObject>();
        let flags_atom = unsafe { AtomicU8::from_ptr(map_ptr.cast::<u8>().add(1)) };
        let e1 = unsafe { (*map_ptr).epoch.load(Ordering::Acquire) };
        if (flags_atom.load(Ordering::Acquire) & ObjectHeaderFlags::LOCKED.bits()) == 0 {
            let attempt = unsafe { map_probe_prim_once(map_ptr, key, hash) };
            fence(Ordering::SeqCst);
            let f2 = flags_atom.load(Ordering::Acquire);
            let e2 = unsafe { (*map_ptr).epoch.load(Ordering::Relaxed) };
            if (f2 & ObjectHeaderFlags::LOCKED.bits()) == 0 && e1 == e2 {
                match attempt {
                    PrimProbe::Found(v) => return PrimLookupOutcome::Found(v),
                    PrimProbe::NotFound => return PrimLookupOutcome::Missing(key),
                    PrimProbe::Retry => {}
                }
            }
        }
        // Contended slow path: root across safepoint backoff.
        let mark = worker.root_mark();
        let r_map = worker.push_root(map);
        let r_key = worker.push_root(key);
        let mut spins: u32 = 0;
        loop {
            let mp = value_as_raw_ptr(worker.get_root(r_map)).cast::<MapObject>();
            let fa = unsafe { AtomicU8::from_ptr(mp.cast::<u8>().add(1)) };
            let e1 = unsafe { (*mp).epoch.load(Ordering::Acquire) };
            if (fa.load(Ordering::Acquire) & ObjectHeaderFlags::LOCKED.bits()) == 0 {
                let k = worker.get_root(r_key);
                let attempt = unsafe { map_probe_prim_once(mp, k, hash) };
                fence(Ordering::SeqCst);
                let f2 = fa.load(Ordering::Acquire);
                let e2 = unsafe { (*mp).epoch.load(Ordering::Relaxed) };
                if (f2 & ObjectHeaderFlags::LOCKED.bits()) == 0 && e1 == e2 {
                    match attempt {
                        PrimProbe::Found(v) => {
                            worker.pop_roots_to(mark);
                            return PrimLookupOutcome::Found(v);
                        }
                        PrimProbe::NotFound => {
                            let relocated_key = worker.get_root(r_key);
                            worker.pop_roots_to(mark);
                            return PrimLookupOutcome::Missing(relocated_key);
                        }
                        PrimProbe::Retry => {}
                    }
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

    pub(super) struct MapWriteGuard {
        obj: *mut MapObject,
    }

    impl MapWriteGuard {
        #[inline]
        pub(super) unsafe fn try_lock(raw: *mut u8) -> Option<Self> {
            if unsafe { try_lock_object(raw) } {
                fence(Ordering::SeqCst);
                Some(Self {
                    obj: raw.cast::<MapObject>(),
                })
            } else {
                None
            }
        }

        #[inline]
        pub(super) fn obj(&self) -> *mut MapObject {
            self.obj
        }

        #[inline]
        pub(super) fn commit(self) {
            unsafe { unlock_map_bump_version(self.obj) };
            std::mem::forget(self);
        }
    }

    impl Drop for MapWriteGuard {
        #[inline]
        fn drop(&mut self) {
            unsafe { unlock_container(self.obj) };
        }
    }
}

/// Single probe of `map_ptr` for a primitive key.
#[inline]
unsafe fn map_probe_prim_once(map_ptr: *mut MapObject, key: Value, hash: u32) -> PrimProbe {
    let (entries_ptr, index_opt, used, cap) = unsafe { map_sync::snapshot_header(map_ptr) };
    if cap == 0 {
        return PrimProbe::NotFound;
    }
    if used > cap {
        return PrimProbe::Retry;
    }
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    let records = unsafe { map_entries_records_ptr(entries_raw) };

    if let Some(idx_ptr) = index_opt {
        let (mask, slot_count) = unsafe { map_sync::snapshot_index_bounds(map_ptr, idx_ptr) };
        if mask.checked_add(1) != Some(slot_count) || (slot_count & mask) != 0 {
            return PrimProbe::Retry;
        }
        let slots = unsafe { map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>()) };
        let mut bucket = (hash as usize) & mask;
        for _ in 0..slot_count {
            let slot = unsafe { map_sync::load_slot(slots.add(bucket)) };
            if slot == 0 {
                return PrimProbe::NotFound;
            }
            if slot != MAP_SLOT_TOMBSTONE && (slot & 0xFFFF_FFFF) == u64::from(hash) {
                #[allow(clippy::cast_possible_truncation)]
                let rec_idx = ((slot >> 32) - 1) as usize;
                if rec_idx >= cap {
                    return PrimProbe::Retry;
                }
                let rec = unsafe { &*records.add(rec_idx) };
                if eq_prim_key(rec.key.get_relaxed(), key) {
                    return PrimProbe::Found(rec.value.get_relaxed());
                }
            }
            bucket = (bucket + 1) & mask;
        }
        return PrimProbe::Retry;
    }

    let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };
    for i in 0..used {
        let h = unsafe { map_sync::load_hash(hashes.add(i)) };
        if h == hash {
            let rec = unsafe { &*records.add(i) };
            if eq_prim_key(rec.key.get_relaxed(), key) {
                return PrimProbe::Found(rec.value.get_relaxed());
            }
        }
    }
    PrimProbe::NotFound
}

/// Result of a primitive-key map lookup.
///
/// On a miss, `Missing` carries the post-GC key value so callers that format
/// `MapKeyNotFound` never dereference a stale pre-safepoint nursery address
/// after a contended lookup.
enum PrimLookupOutcome {
    Found(Value),
    Missing(Value),
}

/// Lock-free lookup of a primitive key in `map` (zero root pushes on uncontended reads).
#[inline]
unsafe fn map_lookup_prim(
    worker: &mut OSWorker,
    map: Value,
    key: Value,
    hash: u32,
) -> PrimLookupOutcome {
    unsafe { map_sync::lookup_prim(worker, map, key, hash) }
}

/// Fast non-resumable `Map.has` for statically-known primitive keys (`string`, `int`, `bool`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_has_prim(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
) -> i64 {
    let w = unsafe { &mut *worker };
    let map = value_from_parts(map_hdr, map_pay);
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        return 0;
    }
    let key = value_from_parts(key_hdr, key_pay);
    let hash = hash_prim_key(key);
    i64::from(matches!(
        unsafe { map_lookup_prim(w, map, key, hash) },
        PrimLookupOutcome::Found(_)
    ))
}

/// Fast non-resumable `map[key]` for statically-known primitive keys (`string`, `int`, `bool`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_get_prim(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let map = value_from_parts(map_hdr, map_pay);
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        w.throw_panic(RtPanic::UserPanic("TypeError: expected map"));
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let key = value_from_parts(key_hdr, key_pay);
    let hash = hash_prim_key(key);
    let missing_key = match unsafe { map_lookup_prim(w, map, key, hash) } {
        PrimLookupOutcome::Found(found) => {
            unsafe { write_out(out, found) };
            return;
        }
        PrimLookupOutcome::Missing(relocated_key) => relocated_key,
    };
    // Cold miss path: keep the post-GC key rooted through error formatting.
    let mark = w.root_mark();
    let r_key = w.push_root(missing_key);
    let k_str = unsafe { format_value_fast(w, w.get_root(r_key), false) }
        .unwrap_or_else(|_| "<key>".to_owned());
    w.pop_roots_to(mark);
    w.throw_panic(RtPanic::MapKeyNotFound { key: &k_str });
    unsafe { write_out(out, Value::NULL) };
}

/// Attempts an allocation-free in-place update or capacity-available insert on a
/// locked (or single-threaded wasm) `MapObject`.
///
/// Consumes `guard`: commits and unlocks on `Some(prev)`, or automatically
/// unlocks via `Drop` on `None` when empty-init or rehash is needed.
#[inline]
unsafe fn map_set_prim_locked_no_alloc(
    w: &mut OSWorker,
    guard: map_sync::MapWriteGuard,
    key: Value,
    val: Value,
    hash: u32,
) -> Option<Value> {
    let obj = guard.obj();
    let entries_ptr = unsafe { (*obj).entries };
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
    if cap == 0 {
        return None;
    }
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    let used = unsafe { (*obj).used } as usize;
    let records = unsafe { map_entries_records_ptr(entries_raw) };
    let index_opt = unsafe { (*obj).index };

    let bucket_opt = if let Some(idx_ptr) = index_opt {
        let mask = unsafe { (*obj).mask } as usize;
        let slots = unsafe { map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>()) };
        let mut bucket = (hash as usize) & mask;
        let mut first_tombstone = None;
        loop {
            let slot = unsafe { map_sync::load_slot(slots.add(bucket)) };
            if slot == 0 {
                break;
            }
            if slot == MAP_SLOT_TOMBSTONE {
                if first_tombstone.is_none() {
                    first_tombstone = Some(bucket);
                }
            } else if (slot & 0xFFFF_FFFF) == u64::from(hash) {
                #[allow(clippy::cast_possible_truncation)]
                let rec_idx = ((slot >> 32) - 1) as usize;
                let rec = unsafe { &*records.add(rec_idx) };
                if eq_prim_key(rec.key.get_relaxed(), key) {
                    let prev = rec.value.get_relaxed();
                    w.heap().store_slot(w.no_gc(), &rec.value, val);
                    guard.commit();
                    return Some(prev);
                }
            }
            bucket = (bucket + 1) & mask;
        }
        Some(first_tombstone.unwrap_or(bucket))
    } else {
        let hashes = unsafe { map_entries_hashes_ptr_raw(entries_raw, cap) };
        for i in 0..used {
            if unsafe { *hashes.add(i) } == hash {
                let rec = unsafe { &*records.add(i) };
                if eq_prim_key(rec.key.get_relaxed(), key) {
                    let prev = rec.value.get_relaxed();
                    w.heap().store_slot(w.no_gc(), &rec.value, val);
                    guard.commit();
                    return Some(prev);
                }
            }
        }
        None
    };

    // Miss: insert in place if capacity & load factor allow (zero GC allocation).
    let live = unsafe { (*obj).len } as usize;
    #[allow(clippy::cast_possible_truncation)]
    let needs_rehash = match index_opt {
        Some(idx_ptr) => {
            let slot_count = unsafe { *idx_ptr.as_ref().slot_count() } as usize;
            used >= cap || (used + 1) * 10 > slot_count * 7
        }
        None => used >= cap,
    };
    if needs_rehash {
        return None;
    }
    let Ok(used_u32) = u32::try_from(used) else {
        return None;
    };
    let no_gc = w.no_gc();
    unsafe {
        let rec = &*records.add(used);
        let hashes = map_entries_hashes_ptr_raw(entries_raw, cap);
        w.heap().store_slot(no_gc, &rec.key, key);
        w.heap().store_slot(no_gc, &rec.value, val);
        map_sync::store_hash(hashes.add(used), hash);
        if let (Some(idx_ptr), Some(bucket)) = (index_opt, bucket_opt) {
            let slots = map_index_slots_ptr(idx_ptr.addr().as_ptr().cast::<u8>());
            map_sync::publish_slot(slots.add(bucket), pack_map_slot(hash, used_u32));
        }
        #[allow(clippy::cast_possible_truncation)]
        map_sync::store_used_and_len(obj, used_u32 + 1, (live + 1) as u32);
    }
    guard.commit();
    Some(Value::NULL)
}

/// Fast non-resumable `map[key] = val` for statically-known primitive keys (`string`, `int`, `bool`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_set_prim(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    val_hdr: u64,
    val_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let map = value_from_parts(map_hdr, map_pay);
    if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
        w.throw_panic(RtPanic::UserPanic("TypeError: expected map for set"));
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let key = value_from_parts(key_hdr, key_pay);
    let val = value_from_parts(val_hdr, val_pay);
    let hash = hash_prim_key(key);

    // Uncontended, allocation-free fast path (zero root pushes; guard unlocks on bail).
    if let Some(guard) = unsafe { map_sync::MapWriteGuard::try_lock(value_as_raw_ptr(map)) }
        && let Some(prev) = unsafe { map_set_prim_locked_no_alloc(w, guard, key, val, hash) }
    {
        unsafe { write_out(out, prev) };
        return;
    }

    // Cold path: empty init, rehash, or lock contention (roots across GC).
    let prev = unsafe { map_set_fast(w, map, key, val) }.unwrap_or(Value::NULL);
    unsafe { write_out(out, prev) };
}

/// Writes a flat `[key0, val0, key1, val1, ...]` array snapshot of `map` to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_entries(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    out: *mut Value,
) {
    let res = unsafe { map_entries(&mut *worker, value_from_parts(map_hdr, map_pay)) };
    unsafe { write_out(out, res) };
}

/// Writes the `index`-th `(key, value)` tuple (or `null` past the end) to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_map_entry_at(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    index: i64,
    out: *mut Value,
) {
    let res = unsafe { map_entry_at(&mut *worker, value_from_parts(map_hdr, map_pay), index) };
    unsafe { write_out(out, res) };
}

/// Sorts a [`BytesObject`] (`uint8array`) in place, ascending.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_sort(worker: *mut OSWorker, bytes_hdr: u64, bytes_pay: u64) {
    unsafe { bytes_sort(&mut *worker, value_from_parts(bytes_hdr, bytes_pay)) };
}

/// Deep-copies `val` (preserving sharing and cycles) into `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_bytes_take_all(
    worker: *mut OSWorker,
    bytes_hdr: u64,
    bytes_pay: u64,
    out: *mut Value,
) {
    let res = unsafe { bytes_take_all(&mut *worker, value_from_parts(bytes_hdr, bytes_pay)) };
    unsafe { write_out(out, res) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_deep_copy(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    out: *mut Value,
) {
    let res = unsafe { deep_copy(&mut *worker, value_from_parts(val_hdr, val_pay)) };
    unsafe { write_out(out, res) };
}

unsafe fn drop_sanitizer_class_name(val: Value) -> String {
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Instance) => {
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls = unsafe { *inst.as_ref().class() };
            unsafe { (**cls.as_ref().name()).to_owned() }
        }
        Some(ObjectLayout::RustInstance) => {
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let cls = unsafe { *ri.as_ref().class() };
            unsafe { (**cls.as_ref().name()).to_owned() }
        }
        Some(other) => format!("{other:?}"),
        None => format!("{:?}", val.type_tag()),
    }
}

unsafe fn drop_finish_object(val: Value) {
    if val.is_borrowed() {
        return;
    }
    let Some(obj) = val.as_ptr() else {
        return;
    };
    let first = unsafe { obj.as_ref() }.header().mark_dropped();
    #[cfg(any(debug_assertions, feature = "verify-drops"))]
    {
        if !first && bex2_heap::verify_drops_enabled() {
            let name = unsafe { drop_sanitizer_class_name(val) };
            #[allow(clippy::print_stderr)]
            {
                eprintln!("DOUBLE DROP on {name}");
            }
            std::process::abort();
        }
        if unsafe { value_layout(val) } == Some(ObjectLayout::Instance) {
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let inst_ref = unsafe { inst.as_ref() };
            let type_args = usize::from(*inst_ref.type_args());
            let fields = usize::from(*inst_ref.fields());
            let slots = unsafe { instance_slots_ptr(raw) };
            for i in 0..fields {
                // SAFETY: `Value::OMITTED` is an immediate value, so an unbarriered
                // store is GC-safe (no heap pointer written).
                unsafe { (*slots.add(type_args + i)).store_pub_unbarriered(Value::OMITTED) };
            }
        }
    }
    #[cfg(not(any(debug_assertions, feature = "verify-drops")))]
    {
        let _ = first;
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_drop_begin(obj_hdr: u64, obj_pay: u64) -> u64 {
    let val = value_from_parts(obj_hdr, obj_pay);
    if val.is_borrowed() {
        return 0;
    }
    let Some(obj) = val.as_ptr() else {
        return 1;
    };
    let header = unsafe { obj.as_ref() }.header();
    let first = header.begin_drop_hook();
    if !first || header.is_dropped() {
        #[cfg(any(debug_assertions, feature = "verify-drops"))]
        if bex2_heap::verify_drops_enabled() {
            let name = unsafe { drop_sanitizer_class_name(val) };
            #[allow(clippy::print_stderr)]
            {
                eprintln!("DOUBLE DROP on {name}");
            }
            std::process::abort();
        }
        return 0;
    }
    1
}

/// Marks `val` with `ValueHeaderFlags::BORROWED = 1` iff it is a non-Copy heap
/// object; primitives and Copy heap objects (`string`, `bigint`, `type`, enum
/// variants, etc.) stay owned (`BORROWED = 0`).
pub(crate) unsafe fn mark_borrowed_value(val: Value) -> Value {
    if !val.is_object() {
        return val;
    }
    match unsafe { value_layout(val) } {
        Some(
            ObjectLayout::Instance
            | ObjectLayout::RustInstance
            | ObjectLayout::Array
            | ObjectLayout::Map
            | ObjectLayout::Tuple
            | ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::HostClosure
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::Bytes
            | ObjectLayout::Future
            | ObjectLayout::SlotRef
            | ObjectLayout::Cell,
        ) => val.with_borrowed(),
        Some(
            ObjectLayout::String
            | ObjectLayout::SmallString
            | ObjectLayout::StringSlice
            | ObjectLayout::BigInt
            | ObjectLayout::EnumVariant
            | ObjectLayout::Type
            | ObjectLayout::Class
            | ObjectLayout::Enum
            | ObjectLayout::Interface
            | ObjectLayout::Package
            | ObjectLayout::TypeAlias
            | ObjectLayout::ImplRule
            | ObjectLayout::ImplRuleTable
            | ObjectLayout::Tombstone
            | ObjectLayout::ArrayStorage
            | ObjectLayout::MapEntries
            | ObjectLayout::MapIndex,
        )
        | None => val,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_mark_borrowed(val_hdr: u64, val_pay: u64, out: *mut Value) {
    let val = value_from_parts(val_hdr, val_pay);
    let res = unsafe { mark_borrowed_value(val) };
    unsafe { write_out(out, res) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_clear_borrowed(val_hdr: u64, val_pay: u64, out: *mut Value) {
    let val = value_from_parts(val_hdr, val_pay);
    unsafe { write_out(out, val.without_borrowed()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_is_owned(val_hdr: u64, val_pay: u64) -> u64 {
    let val = value_from_parts(val_hdr, val_pay);
    u64::from(val.is_owned())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_field_is_owned(
    obj_hdr: u64,
    obj_pay: u64,
    name_hdr: u64,
    name_pay: u64,
) -> u64 {
    let obj_val = value_from_parts(obj_hdr, obj_pay);
    if unsafe { value_layout(obj_val) } != Some(ObjectLayout::Instance) {
        return 0;
    }
    let name_val = value_from_parts(name_hdr, name_pay);
    let Some(field_name) = (unsafe { read_str(name_val) }) else {
        return 0;
    };
    let raw = value_as_raw_ptr(obj_val);
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let cls = unsafe { *inst.as_ref().class() };
    let cls_ref = unsafe { cls.as_ref() };
    let type_args = usize::from(*cls_ref.type_args());
    for (idx, field) in cls_ref.fields().iter().enumerate() {
        if &*field.name == field_name {
            let field_val =
                unsafe { (*instance_slots_ptr(raw).add(type_args + idx)).get_relaxed() };
            return u64::from(field_val.is_owned());
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_drop_finish(obj_hdr: u64, obj_pay: u64) {
    let val = value_from_parts(obj_hdr, obj_pay);
    unsafe { drop_finish_object(val) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_assert_not_dropped(obj_hdr: u64, obj_pay: u64) {
    let val = value_from_parts(obj_hdr, obj_pay);
    if !val.is_object() {
        return;
    }
    if !matches!(
        unsafe { value_layout(val) },
        Some(ObjectLayout::Instance | ObjectLayout::RustInstance)
    ) {
        return;
    }
    let Some(obj) = val.as_ptr() else {
        return;
    };
    if unsafe { obj.as_ref() }.header().is_dropped() {
        let name = unsafe { drop_sanitizer_class_name(val) };
        #[allow(clippy::print_stderr)]
        {
            eprintln!("USE AFTER DROP on {name}");
        }
        std::process::abort();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_closure_mark_drop_thunk(closure_hdr: u64, closure_pay: u64) {
    let val = value_from_parts(closure_hdr, closure_pay);
    if unsafe { value_layout(val) } != Some(ObjectLayout::Closure) {
        return;
    }
    let layout_ptr = unsafe {
        value_as_raw_ptr(val)
            .cast::<u8>()
            .add(core::mem::offset_of!(ClosureObject, layout))
            .cast::<bex2_heap_types::CalleeLayout>()
    };
    unsafe { layout_ptr.write((*layout_ptr).with_drop_thunk()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_closure_take_drop_thunk(
    closure_hdr: u64,
    closure_pay: u64,
    out: *mut Value,
) {
    let val = value_from_parts(closure_hdr, closure_pay);
    if unsafe { value_layout(val) } != Some(ObjectLayout::Closure) {
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let cl = unsafe {
        ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(value_as_raw_ptr(val).cast()))
    };
    let cl_ref = unsafe { cl.as_ref() };
    if !cl_ref.layout().has_drop_thunk() {
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let func_ref = unsafe { cl_ref.function().as_ref() };
    if func_ref.capture_count == 0 {
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let caps = cl_ref.captures();
    let Some(last) = caps.last() else {
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let cell = unsafe { last.cell.as_ref() };
    // SAFETY: writing `Value::NULL` (an immediate non-object value) requires no write barrier.
    let thunk = unsafe { cell.value.swap_unbarriered(Value::NULL) };
    unsafe { write_out(out, thunk) };
}

#[inline]
pub(crate) unsafe fn is_potentially_droppable_value(val: Value) -> bool {
    if val.is_borrowed() || !val.is_object() {
        return false;
    }
    match unsafe { value_layout(val) } {
        Some(
            ObjectLayout::Instance
            | ObjectLayout::Array
            | ObjectLayout::Map
            | ObjectLayout::Tuple
            | ObjectLayout::Closure
            | ObjectLayout::Future,
        ) => true,
        Some(ObjectLayout::SlotRef) => {
            let sr = unsafe { &*value_as_raw_ptr(val).cast::<SlotRefObject>() };
            sr.kind == SLOT_REF_CELL
        }
        Some(ObjectLayout::BoundMethod) => {
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let recv = unsafe { *bm.as_ref().receiver() };
            unsafe { is_potentially_droppable_value(recv) }
        }
        Some(ObjectLayout::RustInstance) => {
            if unsafe { bex2_scheduler::borrow_mutex(val) }.is_some()
                || unsafe { bex2_scheduler::borrow_channel_val(val) }.is_some()
            {
                return true;
            }
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let cls = unsafe { *ri.as_ref().class() };
            unsafe { cls.as_ref().drop_hook().get().is_some() }
        }
        _ => false,
    }
}

unsafe fn find_drop_baml_method(
    cls: ThinPtr<bex2_heap_types::ClassObject>,
) -> Option<ThinPtr<bex2_heap_types::RawFunctionObject>> {
    let cls_ref = unsafe { cls.as_ref() };
    cls_ref.drop_hook().get()?;
    let methods = unsafe { cls_ref.methods().as_slice_unchecked() };
    methods
        .iter()
        .find(|e| &*e.key == bex2_abi::CLASS_HOOK_DROP_BAML)
        .map(|e| e.value)
}

unsafe fn build_drop_baml_thunk(
    w: &mut OSWorker,
    r_inst: usize,
    cls: ThinPtr<bex2_heap_types::ClassObject>,
    raw_fn: ThinPtr<bex2_heap_types::RawFunctionObject>,
    is_rust_instance: bool,
) -> Value {
    let cls_ref = unsafe { cls.as_ref() };
    let expected_ta = usize::try_from(unsafe { raw_fn.as_ref().type_args.len() }).unwrap_or(0);
    let type_args = usize::from(*cls_ref.type_args());
    let unknown_ty = w.sentinels().unknown_type;
    let live_inst = w.get_root(r_inst);
    let cur_raw = value_as_raw_ptr(live_inst);
    let mut ta_ptrs = Vec::with_capacity(expected_ta);
    if is_rust_instance {
        let live_ri = unsafe {
            ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(cur_raw.cast()))
        };
        let slots = unsafe { live_ri.as_ref().slots() };
        for i in 0..expected_ta {
            ta_ptrs.push(slots.get(i).copied().unwrap_or(unknown_ty));
        }
    } else {
        for i in 0..expected_ta {
            let ptr = if i < type_args {
                let tv = unsafe { (*instance_slots_ptr(cur_raw).add(i)).get_relaxed() };
                if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
                    unsafe {
                        ThinPtr::<bex2_heap_types::TypeObject>::from_addr(NonNull::new_unchecked(
                            value_as_raw_ptr(tv).cast(),
                        ))
                    }
                } else {
                    unknown_ty
                }
            } else {
                unknown_ty
            };
            ta_ptrs.push(ptr);
        }
    }
    let bound_len = type_args.min(expected_ta);
    unsafe {
        crate::reflect::callable::alloc_bound_method_val(
            w,
            raw_fn.as_ref().entry,
            raw_fn,
            live_inst,
            &ta_ptrs,
            bound_len,
        )
    }
}

/// One step of dynamic deterministic drop for opaque owned values (`T`, `unknown`,
/// non-callable interfaces) driven by `baml._drop_dynamic`:
/// - For an `Instance` with a `baml.Drop` hook not yet dispatched, re-pushes the
///   instance onto `stack` (when it has fields) and returns its `$hook.drop_baml`
///   thunk so fields are inspected and dropped *after* `drop(last self)` finishes.
/// - Otherwise pushes any potentially-droppable child elements/fields onto `stack`
///   in reverse order so LIFO popping preserves pre-order DFS.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_drop_step(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    stack_hdr: u64,
    stack_pay: u64,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let val = value_from_parts(val_hdr, val_pay);
    if val.is_borrowed() || !unsafe { is_potentially_droppable_value(val) } {
        return;
    }
    let stack = value_from_parts(stack_hdr, stack_pay);
    let w = unsafe { &mut *worker };

    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Closure) => {
            unsafe { baml_rt_closure_take_drop_thunk(val_hdr, val_pay, out) };
        }
        Some(ObjectLayout::SlotRef) => {
            let sr = unsafe { &*value_as_raw_ptr(val).cast::<SlotRefObject>() };
            if sr.kind == SLOT_REF_CELL {
                let base = sr.base.get_relaxed();
                if unsafe { value_layout(base) } == Some(ObjectLayout::Cell) {
                    let cell = unsafe { &*value_as_raw_ptr(base).cast::<CellObject>() };
                    // SAFETY: writing `Value::NULL` (non-object) requires no GC write barrier.
                    let cur = unsafe { cell.value.swap_unbarriered(Value::NULL) };
                    if unsafe { is_potentially_droppable_value(cur) } {
                        let mark = w.root_mark();
                        let r_stack = w.push_root(stack);
                        let r_cur = w.push_root(cur);
                        let (cur_stack, cur_val) = (w.get_root(r_stack), w.get_root(r_cur));
                        unsafe { array_push(w, cur_stack, cur_val) };
                        w.pop_roots_to(mark);
                    }
                }
            }
        }
        Some(ObjectLayout::BoundMethod) => {
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let recv = unsafe { *bm.as_ref().receiver() };
            if unsafe { is_potentially_droppable_value(recv) } {
                let mark = w.root_mark();
                let r_stack = w.push_root(stack);
                let r_recv = w.push_root(recv);
                let (cur_stack, cur_recv) = (w.get_root(r_stack), w.get_root(r_recv));
                unsafe { array_push(w, cur_stack, cur_recv) };
                w.pop_roots_to(mark);
            }
        }
        Some(ObjectLayout::Array) => {
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            let r_stack = w.push_root(stack);
            let (len, _) = unsafe {
                snapshot_array_len_and_storage(value_as_raw_ptr(val).cast::<ArrayObject>())
            };
            for i in (0..len).rev() {
                let cur_arr = w.get_root(r_arr);
                let (cur_len, st) = unsafe {
                    snapshot_array_len_and_storage(value_as_raw_ptr(cur_arr).cast::<ArrayObject>())
                };
                if i >= cur_len {
                    continue;
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if unsafe { is_potentially_droppable_value(elem) } {
                    let cur_stack = w.get_root(r_stack);
                    unsafe { array_push(w, cur_stack, elem) };
                }
            }
            w.pop_roots_to(mark);
        }
        Some(ObjectLayout::Tuple) => {
            let mark = w.root_mark();
            let r_tup = w.push_root(val);
            let r_stack = w.push_root(stack);
            let tup = unsafe {
                ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let len = unsafe { *tup.as_ref().len() } as usize;
            for i in (0..len).rev() {
                let cur_raw = value_as_raw_ptr(w.get_root(r_tup));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                if unsafe { is_potentially_droppable_value(elem) } {
                    let cur_stack = w.get_root(r_stack);
                    unsafe { array_push(w, cur_stack, elem) };
                }
            }
            w.pop_roots_to(mark);
        }
        Some(ObjectLayout::Map) => {
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            let r_stack = w.push_root(stack);
            let entries = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let rooted: Vec<(usize, usize)> = entries
                .into_iter()
                .map(|(k, v, _)| (w.push_root(k), w.push_root(v)))
                .collect();
            for &(_, r_v) in rooted.iter().rev() {
                let v = w.get_root(r_v);
                if unsafe { is_potentially_droppable_value(v) } {
                    let cur_stack = w.get_root(r_stack);
                    unsafe { array_push(w, cur_stack, v) };
                }
            }
            for &(r_k, _) in rooted.iter().rev() {
                let k = w.get_root(r_k);
                if unsafe { is_potentially_droppable_value(k) } {
                    let cur_stack = w.get_root(r_stack);
                    unsafe { array_push(w, cur_stack, k) };
                }
            }
            w.pop_roots_to(mark);
        }
        Some(ObjectLayout::Instance) => {
            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            let r_stack = w.push_root(stack);
            let inst = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let cls = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls.as_ref() };
            let type_args = usize::from(*cls_ref.type_args());
            let fields = cls_ref.fields().len();
            if let Some(raw_fn) = unsafe { find_drop_baml_method(cls) } {
                let header = unsafe { inst.cast::<Object>().as_ref() }.header();
                if header.try_dispatch_drop_hook() {
                    let (cur_stack, cur_inst) = (w.get_root(r_stack), w.get_root(r_inst));
                    unsafe { array_push(w, cur_stack, cur_inst) };
                    let thunk = unsafe { build_drop_baml_thunk(w, r_inst, cls, raw_fn, false) };
                    unsafe { write_out(out, thunk) };
                } else if header.is_dropped() {
                    unsafe { drop_finish_object(w.get_root(r_inst)) };
                } else {
                    for i in (0..fields).rev() {
                        let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                        let fval = unsafe {
                            (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed()
                        };
                        if unsafe { is_potentially_droppable_value(fval) } {
                            let cur_stack = w.get_root(r_stack);
                            unsafe { array_push(w, cur_stack, fval) };
                        }
                    }
                    unsafe { drop_finish_object(w.get_root(r_inst)) };
                }
            } else {
                for i in (0..fields).rev() {
                    let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                    let fval =
                        unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                    if unsafe { is_potentially_droppable_value(fval) } {
                        let cur_stack = w.get_root(r_stack);
                        unsafe { array_push(w, cur_stack, fval) };
                    }
                }
            }
            w.pop_roots_to(mark);
        }
        Some(ObjectLayout::Future) => {
            let mark = w.root_mark();
            let r_stack = w.push_root(stack);
            let fut = unsafe {
                ThinPtr::<bex2_heap_types::FutureObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            let header = unsafe { fut.cast::<Object>().as_ref() }.header();
            if header.try_dispatch_drop_hook() {
                let fut_ref = unsafe { fut.as_ref() };
                // SeqCst fetch_or pairs with `future_settle_with_release`'s SeqCst CAS
                // on `state` + `future_take_dropped_handle_payload`'s SeqCst load of
                // `flags` (Dekker): at least one side observes both settled + dropped.
                let prev_flags = fut_ref.flags.fetch_or(
                    bex2_heap_types::FutureFlags::HANDLE_DROPPED.bits(),
                    Ordering::SeqCst,
                );
                let state = fut_ref.state.load(Ordering::SeqCst);
                let observed = (prev_flags & bex2_heap_types::FutureFlags::OBSERVED.bits()) != 0;
                if !observed
                    && matches!(
                        state,
                        bex2_heap_types::FUTURE_READY | bex2_heap_types::FUTURE_ERROR
                    )
                {
                    let claim_prev = fut_ref.flags.fetch_or(
                        bex2_heap_types::FutureFlags::PAYLOAD_DROPPED.bits(),
                        Ordering::AcqRel,
                    );
                    if (claim_prev
                        & (bex2_heap_types::FutureFlags::OBSERVED.bits()
                            | bex2_heap_types::FutureFlags::PAYLOAD_DROPPED.bits()))
                        == 0
                    {
                        // SAFETY: writing `Value::NULL` (non-object) requires no GC write barrier.
                        let inner =
                            OwnedValue::new(unsafe { fut_ref.value.swap_unbarriered(Value::NULL) });
                        if unsafe { is_potentially_droppable_value(inner.peek()) } {
                            let r_inner = w.push_root(inner.store_into());
                            let (cur_stack, cur_inner) = (w.get_root(r_stack), w.get_root(r_inner));
                            unsafe { array_push(w, cur_stack, cur_inner) };
                        } else {
                            inner.drop_with(&mut worker_drop_sink(w));
                        }
                    }
                }
                header.mark_dropped();
            }
            w.pop_roots_to(mark);
        }
        Some(ObjectLayout::RustInstance) => {
            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            let r_stack = w.push_root(stack);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(val).cast(),
                ))
            };
            if let Some(m) = unsafe { bex2_scheduler::borrow_mutex(val) } {
                let header = unsafe { ri.cast::<Object>().as_ref() }.header();
                if header.try_dispatch_drop_hook() {
                    if let Some(inner) = m.release_handle() {
                        let owned = OwnedValue::new(inner);
                        if unsafe { is_potentially_droppable_value(owned.peek()) } {
                            let r_inner = w.push_root(owned.store_into());
                            let (cur_stack, cur_inner) = (w.get_root(r_stack), w.get_root(r_inner));
                            unsafe { array_push(w, cur_stack, cur_inner) };
                        } else {
                            owned.drop_with(&mut worker_drop_sink(w));
                        }
                    }
                    let cur_ri = unsafe {
                        ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                            value_as_raw_ptr(w.get_root(r_inst)).cast(),
                        ))
                    };
                    unsafe { cur_ri.cast::<Object>().as_ref() }
                        .header()
                        .mark_dropped();
                } else {
                    #[cfg(any(debug_assertions, feature = "verify-drops"))]
                    if header.is_dropped() && bex2_heap::verify_drops_enabled() {
                        let msg = baml_words::MUTEX;
                        #[allow(clippy::print_stderr)]
                        {
                            eprintln!("DOUBLE DROP on {msg}");
                        }
                        std::process::abort();
                    }
                }
                w.pop_roots_to(mark);
                return;
            }
            if let Some(ch) = unsafe { bex2_scheduler::borrow_channel_val(val) } {
                let header = unsafe { ri.cast::<Object>().as_ref() }.header();
                if header.try_dispatch_drop_hook() {
                    if let Some(drained) = ch.release_handle() {
                        let mut rooted = Vec::new();
                        for item in drained {
                            let owned = OwnedValue::new(item);
                            if unsafe { is_potentially_droppable_value(owned.peek()) } {
                                rooted.push(w.push_root(owned.store_into()));
                            } else {
                                owned.drop_with(&mut worker_drop_sink(w));
                            }
                        }
                        for &r_item in rooted.iter().rev() {
                            let cur_stack = w.get_root(r_stack);
                            let cur_item = w.get_root(r_item);
                            unsafe { array_push(w, cur_stack, cur_item) };
                        }
                    }
                    let cur_ri = unsafe {
                        ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                            value_as_raw_ptr(w.get_root(r_inst)).cast(),
                        ))
                    };
                    unsafe { cur_ri.cast::<Object>().as_ref() }
                        .header()
                        .mark_dropped();
                } else {
                    #[cfg(any(debug_assertions, feature = "verify-drops"))]
                    if header.is_dropped() && bex2_heap::verify_drops_enabled() {
                        #[allow(clippy::print_stderr)]
                        {
                            eprintln!("DOUBLE DROP on Channel");
                        }
                        std::process::abort();
                    }
                }
                w.pop_roots_to(mark);
                return;
            }
            let cls = unsafe { *ri.as_ref().class() };
            if let Some(raw_fn) = unsafe { find_drop_baml_method(cls) } {
                let header = unsafe { ri.cast::<Object>().as_ref() }.header();
                if header.try_dispatch_drop_hook() {
                    let (cur_stack, cur_inst) = (w.get_root(r_stack), w.get_root(r_inst));
                    unsafe { array_push(w, cur_stack, cur_inst) };
                    let thunk = unsafe { build_drop_baml_thunk(w, r_inst, cls, raw_fn, true) };
                    unsafe { write_out(out, thunk) };
                } else {
                    unsafe { drop_finish_object(w.get_root(r_inst)) };
                }
            }
            w.pop_roots_to(mark);
        }
        _ => {}
    }
}

/// Returns `1` iff `arr` is empty or its first element is a primitive sortable
/// domain (`int`, `float`, `bool`, `bigint`, or `string`), `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_array_is_primitive(arr_hdr: u64, arr_pay: u64) -> u64 {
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
                    | ObjectLayout::SmallString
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

/// Preserves/transfers the active catch handler's `Context` (`stack_trace` and
/// `cause`) from `src` to `dst` (`baml.errors.UnknownError._preserve_context`).
///
/// Non-allocating and GC-safe: if `worker` is currently inside a catch handler
/// whose `handling_ctx.error` matches `src`, records `(dst, handling_ctx)` so a
/// subsequent `throw dst` retargets that context onto `dst`; otherwise a no-op.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_preserve_error_context(
    worker: *mut OSWorker,
    src_hdr: u64,
    src_pay: u64,
    dst_hdr: u64,
    dst_pay: u64,
) {
    if worker.is_null() {
        return;
    }
    let src = value_from_parts(src_hdr, src_pay);
    let dst = value_from_parts(dst_hdr, dst_pay);
    unsafe { (*worker).preserve_error_context(src, dst) };
}

/// BAML's total float order: `-inf < ... < -0.0 == 0.0 < ... < +inf < NaN`, `NaN == NaN`.
#[inline]
pub(crate) fn cmp_float_total(a: f64, b: f64) -> std::cmp::Ordering {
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
    arr_hdr: u64,
    arr_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let arr = value_from_parts(arr_hdr, arr_pay);
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        w.throw_error(RtError::InvalidArgument(
            "array_primitive_sort expected an array",
        ));
        unsafe { write_out(out, Value::NULL) };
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
        unsafe { write_out(out, res) };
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
                    ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice,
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
        w.throw_error(RtError::InvalidArgument(
            err_msg.unwrap_or("invalid array for primitive sort"),
        ));
        unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, res) };
}

/// Dereferences any `CellObject` indirections on `val` (up to `MAX_RECURSION_DEPTH`).
pub(crate) fn unwrap_cells(mut v: Value) -> Option<Value> {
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

/// Resolves a **custom (non-default)** implementation of `iface` method `method_idx`
/// for `val`, returning `None` if no rule matches or the matched rule only points to
/// the interface's default / structural-default implementation.
pub(crate) unsafe fn resolve_custom_interface_method(
    w: &OSWorker,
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
        .and_then(ArenaOption::as_option)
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

pub(crate) fn ordering_from_baml_value(
    w: &OSWorker,
    ordering_enum: Option<ThinPtr<EnumObject>>,
    val: Value,
) -> Option<std::cmp::Ordering> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::EnumVariant) {
        return None;
    }
    let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
    let is_ordering = if let Some(expected) = ordering_enum.or_else(|| w.runtime().ordering_enum())
    {
        ev.owner == expected
    } else {
        let owner = unsafe { ev.owner.as_ref() };
        owner.package().is_some_and(|p| unsafe {
            p.as_ref().kind
                == bex2_heap_types::PackageKind::Language(bex2_heap_types::LangPackage::Baml)
        }) && owner.namespace_path().as_deref() == Some("ops")
            && &**owner.name() == "Ordering"
    };
    if !is_ordering {
        return None;
    }
    match &*ev.name {
        "Less" => Some(std::cmp::Ordering::Less),
        "Equal" => Some(std::cmp::Ordering::Equal),
        "Greater" => Some(std::cmp::Ordering::Greater),
        _ => None,
    }
}

pub(crate) fn ordering_to_baml_value(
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
pub(crate) unsafe fn value_kind_rank(val: Value) -> u8 {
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
            ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => 10,
            _ => 20u8.saturating_add(layout as u8),
        }
    } else {
        255
    }
}

/// Fast-path structural comparison; bails with [`NeedsResumable`] on the first
/// custom `baml.ops.Compare.cmp` override.
pub(crate) unsafe fn compare_structural_fast(
    w: &mut OSWorker,
    compare_iface: Option<ThinPtr<InterfaceObject>>,
    lhs: Value,
    rhs: Value,
) -> Result<std::cmp::Ordering, NeedsResumable> {
    let mut active = Vec::new();
    unsafe { compare_structural_depth_fast(w, compare_iface, lhs, rhs, &mut active, false, 0) }
}

pub(crate) unsafe fn compare_structural_depth_fast(
    w: &mut OSWorker,
    compare_iface: Option<ThinPtr<InterfaceObject>>,
    lhs: Value,
    rhs: Value,
    active: &mut Vec<(usize, usize)>,
    allow_custom: bool,
    depth: usize,
) -> Result<std::cmp::Ordering, NeedsResumable> {
    use std::cmp::Ordering as StdOrdering;

    if depth >= MAX_RECURSION_DEPTH {
        return Ok(StdOrdering::Equal);
    }
    let (Some(lhs), Some(rhs)) = (unwrap_cells(lhs), unwrap_cells(rhs)) else {
        return Ok(StdOrdering::Equal);
    };
    if lhs.without_borrowed().to_words() == rhs.without_borrowed().to_words() {
        return Ok(StdOrdering::Equal);
    }

    if lhs.is_null() && rhs.is_null() {
        return Ok(StdOrdering::Equal);
    }
    if let (Some(a), Some(b)) = (lhs.as_boolean(), rhs.as_boolean()) {
        return Ok(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        return Ok(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        return Ok(cmp_float_total(a, b));
    }

    let ll = unsafe { value_layout(lhs) };
    let rl = unsafe { value_layout(rhs) };
    match (ll, rl) {
        (
            Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice),
            Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice),
        ) => {
            let sa = unsafe { read_str(lhs) }.unwrap_or("");
            let sb = unsafe { read_str(rhs) }.unwrap_or("");
            return Ok(sa.cmp(sb));
        }
        (Some(ObjectLayout::BigInt), Some(ObjectLayout::BigInt)) => {
            let ba = unsafe { bigint_to_num(lhs) };
            let bb = unsafe { bigint_to_num(rhs) };
            return Ok(ba.cmp(&bb));
        }
        (Some(ObjectLayout::Bytes), Some(ObjectLayout::Bytes)) => {
            let ba = unsafe { read_bytes_slice(lhs) }.unwrap_or(&[]);
            let bb = unsafe { read_bytes_slice(rhs) }.unwrap_or(&[]);
            return Ok(atomic_bytes_cmp(ba, bb));
        }
        _ => {}
    }

    if allow_custom
        && unsafe { resolve_custom_interface_method(w, lhs, compare_iface, 0).is_some() }
    {
        return Err(NeedsResumable);
    }

    let kl = unsafe { value_kind_rank(lhs) };
    let kr = unsafe { value_kind_rank(rhs) };
    if kl != kr {
        return Ok(kl.cmp(&kr));
    }

    match ll {
        Some(ObjectLayout::EnumVariant) => {
            let ea = value_as_raw_ptr(lhs).cast::<EnumVariantObject>();
            let eb = value_as_raw_ptr(rhs).cast::<EnumVariantObject>();
            if unsafe { (*ea).owner == (*eb).owner } {
                Ok(unsafe { (*ea).index.cmp(&(*eb).index) })
            } else {
                Ok(unsafe { (*ea).type_tag.raw().cmp(&(*eb).type_tag.raw()) })
            }
        }
        Some(ObjectLayout::Tuple) => {
            let pa = value_raw_payload(lhs);
            let pb = value_raw_payload(rhs);
            if pa == 0 || pb == 0 {
                return Ok(StdOrdering::Equal);
            }
            if active.iter().any(|&(ra, rb)| {
                value_raw_payload(w.get_root(ra)) == pa && value_raw_payload(w.get_root(rb)) == pb
            }) {
                return Ok(StdOrdering::Equal);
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
                    break Ok(len_a.cmp(&len_b));
                }
                let ea = unsafe { (*tuple_data_ptr(cur_l).add(i)).value };
                let eb = unsafe { (*tuple_data_ptr(cur_r).add(i)).value };
                match unsafe {
                    compare_structural_depth_fast(w, compare_iface, ea, eb, active, true, depth + 1)
                } {
                    Ok(StdOrdering::Equal) => i += 1,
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
                return Ok(StdOrdering::Equal);
            }
            if active.iter().any(|&(ra, rb)| {
                value_raw_payload(w.get_root(ra)) == pa && value_raw_payload(w.get_root(rb)) == pb
            }) {
                return Ok(StdOrdering::Equal);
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
                    break Ok(len_a.cmp(&len_b));
                }
                let da = unsafe { array_storage_data_ptr(sta.addr().as_ptr().cast::<u8>()) };
                let db = unsafe { array_storage_data_ptr(stb.addr().as_ptr().cast::<u8>()) };
                let ea = unsafe { (*da.add(i)).get_relaxed() };
                let eb = unsafe { (*db.add(i)).get_relaxed() };
                match unsafe {
                    compare_structural_depth_fast(w, compare_iface, ea, eb, active, true, depth + 1)
                } {
                    Ok(StdOrdering::Equal) => i += 1,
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
                return Ok(StdOrdering::Equal);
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
                return Ok(ta_raw.cmp(&tb_raw));
            }
            if active.iter().any(|&(ra, rb)| {
                value_raw_payload(w.get_root(ra)) == pa && value_raw_payload(w.get_root(rb)) == pb
            }) {
                return Ok(StdOrdering::Equal);
            }
            let ca_ref = unsafe { ca.as_ref() };
            let type_args = usize::from(*ca_ref.type_args());
            let field_count = usize::from(*ca_ref.field_count());

            let mark = w.root_mark();
            let rl = w.push_root(lhs);
            let rr = w.push_root(rhs);
            active.push((rl, rr));

            let mut result = Ok(StdOrdering::Equal);
            for i in 0..field_count {
                let cur_l = value_as_raw_ptr(w.get_root(rl));
                let cur_r = value_as_raw_ptr(w.get_root(rr));
                let fl = unsafe { (*instance_slots_ptr(cur_l).add(type_args + i)).get_relaxed() };
                let fr = unsafe { (*instance_slots_ptr(cur_r).add(type_args + i)).get_relaxed() };
                match unsafe {
                    compare_structural_depth_fast(w, compare_iface, fl, fr, active, true, depth + 1)
                } {
                    Ok(StdOrdering::Equal) => {}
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
        _ => Ok(StdOrdering::Equal),
    }
}

#[inline]
pub(crate) fn push_framed_hash_bytes(buf: &mut Vec<u8>, tag_byte: u8, bytes: &[u8]) {
    buf.push(tag_byte);
    buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    buf.extend_from_slice(bytes);
}

/// Returns `true` iff `val` is a `RustInstanceObject` of `baml.hash.DefaultHasher`.
#[inline]
pub(crate) unsafe fn is_default_hasher(w: &OSWorker, val: Value) -> bool {
    let Some(cls) = w.runtime().well_known_class(WellKnownClass::DefaultHasher) else {
        return false;
    };
    if unsafe { value_layout(val) } != Some(ObjectLayout::RustInstance) {
        return false;
    }
    let Some(obj) = val.as_ptr() else {
        return false;
    };
    let inst = unsafe { obj.cast::<RustInstanceObject>().as_ref() };
    *inst.class() == cls
}

/// Looks up a raw 3-arg BEP-092 C-ABI handle on `DefaultHasher` (`$hasher.<name>`,
/// falling back to `<name>` for synthetic runtime unit tests).
#[inline]
unsafe fn lookup_default_hasher_bep092_fn(
    w: &OSWorker,
    internal_name: &str,
    fallback_name: &str,
) -> Option<*const u8> {
    let cls = w
        .runtime()
        .well_known_class(WellKnownClass::DefaultHasher)?;
    let cls_ref = unsafe { cls.as_ref() };
    let methods = unsafe { cls_ref.methods().as_slice_unchecked() };
    let mut fallback = None;
    for MapEntry {
        key: mname,
        value: func,
    } in methods
    {
        if &**mname == internal_name {
            return Some(unsafe { func.as_ref().entry.as_ptr().as_ptr().cast_const() });
        }
        if &**mname == fallback_name {
            fallback = Some(unsafe { func.as_ref().entry.as_ptr().as_ptr().cast_const() });
        }
    }
    fallback
}

pub(crate) unsafe fn new_default_hasher_via_class(w: &mut OSWorker) -> Value {
    let Some(fn_ptr) = (unsafe { lookup_default_hasher_bep092_fn(w, "$hasher.new", "new") }) else {
        return Value::NULL;
    };
    let new_fn: unsafe extern "C" fn(*mut OSWorker, *const Value, *mut Value) =
        unsafe { std::mem::transmute(fn_ptr) };
    let mut out = Value::NULL;
    unsafe { new_fn(w, ptr::null(), &raw mut out) };
    out
}

pub(crate) unsafe fn write_default_hasher_via_class(
    w: &mut OSWorker,
    hasher: Value,
    bytes_val: Value,
) {
    let Some(fn_ptr) = (unsafe { lookup_default_hasher_bep092_fn(w, "$hasher._write", "_write") })
    else {
        return;
    };
    let write_fn: unsafe extern "C" fn(*mut OSWorker, *const Value, *mut Value) =
        unsafe { std::mem::transmute(fn_ptr) };
    let argv = [hasher, bytes_val];
    let mut out = Value::NULL;
    unsafe { write_fn(w, argv.as_ptr(), &raw mut out) };
}

pub(crate) unsafe fn finish_default_hasher_via_class(w: &mut OSWorker, hasher: Value) -> Value {
    let Some(fn_ptr) =
        (unsafe { lookup_default_hasher_bep092_fn(w, "$hasher._finish", "_finish") })
    else {
        return Value::int(0);
    };
    let finish_fn: unsafe extern "C" fn(*mut OSWorker, *const Value, *mut Value) =
        unsafe { std::mem::transmute(fn_ptr) };
    let argv = [hasher];
    let mut out = Value::NULL;
    unsafe { finish_fn(w, argv.as_ptr(), &raw mut out) };
    out
}

/// Fast-path structural hashing when `state` is `baml.hash.DefaultHasher` and no
/// nested values override `baml.Hash.hash`; bails with [`NeedsResumable`] otherwise.
pub(crate) unsafe fn hash_structural_fast(
    w: &mut OSWorker,
    equals_iface: Option<ThinPtr<InterfaceObject>>,
    val: Value,
    state: Value,
) -> Result<(), NeedsResumable> {
    if !unsafe { is_default_hasher(w, state) } {
        return Err(NeedsResumable);
    }
    let mark = w.root_mark();
    let r_state = w.push_root(state);
    let mut buf = Vec::with_capacity(64);
    let mut active = Vec::new();
    let res = unsafe {
        hash_structural_depth_fast(w, equals_iface, val, &mut buf, &mut active, false, 0)
    };
    match res {
        Ok(true) => {
            if !buf.is_empty() {
                let bytes_val = w.alloc_bytes_val(&buf);
                let cur_state = w.get_root(r_state);
                unsafe { write_default_hasher_via_class(w, cur_state, bytes_val) };
            }
            w.pop_roots_to(mark);
            Ok(())
        }
        Ok(false) => {
            w.pop_roots_to(mark);
            Ok(())
        }
        Err(NeedsResumable) => {
            w.pop_roots_to(mark);
            Err(NeedsResumable)
        }
    }
}

pub(crate) unsafe fn hash_structural_depth_fast(
    w: &mut OSWorker,
    equals_iface: Option<ThinPtr<InterfaceObject>>,
    val: Value,
    buf: &mut Vec<u8>,
    active: &mut Vec<usize>,
    allow_custom: bool,
    depth: usize,
) -> Result<bool, NeedsResumable> {
    if depth >= MAX_RECURSION_DEPTH {
        w.throw_panic(RtPanic::UserPanic("Cannot hash a cyclic value"));
        return Ok(false);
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
            w.throw_panic(RtPanic::UserPanic("Cannot hash a cyclic value"));
            return Ok(false);
        }
        let rv = w.push_root(val);
        active.push(rv);
        Some(rv)
    } else {
        None
    };

    let finish_scope =
        |w: &mut OSWorker, active: &mut Vec<usize>, res: Result<bool, NeedsResumable>| {
            if r_val.is_some() {
                active.pop();
            }
            w.pop_roots_to(mark);
            res
        };

    if layout == Some(ObjectLayout::Cell) {
        let ptr = value_as_raw_ptr(val).cast::<CellObject>();
        let inner = unsafe { (*ptr).value.get_relaxed() };
        let res = unsafe {
            hash_structural_depth_fast(w, equals_iface, inner, buf, active, allow_custom, depth + 1)
        };
        return finish_scope(w, active, res);
    }

    // Honor custom `baml.ops.Equals.hash` overrides on nested nominal values.
    if allow_custom
        && matches!(
            layout,
            Some(ObjectLayout::Instance | ObjectLayout::RustInstance | ObjectLayout::EnumVariant)
        )
        && let Some(hash_idx) = find_equals_hash_method_idx(w, equals_iface)
        && unsafe { resolve_custom_interface_method(w, val, equals_iface, hash_idx).is_some() }
    {
        return finish_scope(w, active, Err(NeedsResumable));
    }

    if val.is_null() {
        buf.push(0);
        return finish_scope(w, active, Ok(true));
    }
    if let Some(i) = val.as_int() {
        push_framed_hash_bytes(buf, 1, &i.to_le_bytes());
        return finish_scope(w, active, Ok(true));
    }
    if let Some(b) = val.as_boolean() {
        buf.push(2);
        buf.push(u8::from(b));
        return finish_scope(w, active, Ok(true));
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
        return finish_scope(w, active, Ok(true));
    }
    if val.is_omitted() {
        w.throw_panic(RtPanic::UserPanic("Cannot hash an omitted argument"));
        return finish_scope(w, active, Ok(false));
    }

    match layout {
        Some(ObjectLayout::BigInt) => {
            let bi = unsafe { bigint_to_num(val) };
            push_framed_hash_bytes(buf, 4, &bi.to_signed_bytes_le());
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => {
            let bytes = unsafe { read_string_bytes(val) }.unwrap_or(&[]);
            push_framed_hash_bytes(buf, 5, bytes);
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::Bytes) => {
            let bytes = copy_atomic_bytes(unsafe { read_bytes_slice(val) }.unwrap_or(&[]));
            push_framed_hash_bytes(buf, 6, &bytes);
            finish_scope(w, active, Ok(true))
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
                match unsafe {
                    hash_structural_depth_fast(w, equals_iface, elem, buf, active, true, depth + 1)
                } {
                    Ok(true) => {}
                    other => return finish_scope(w, active, other),
                }
                i += 1;
            }
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::Map) => {
            let rv = r_val.expect("map is rooted");
            let raw_entries = unsafe { snapshot_map_entries_rooted(w, rv) };
            let entry_roots: Vec<(usize, usize)> = raw_entries
                .into_iter()
                .map(|(k, v, _)| (w.push_root(k), w.push_root(v)))
                .collect();

            let mut entry_hashes: Vec<u64> = Vec::with_capacity(entry_roots.len());
            for (rk, rv_item) in entry_roots {
                let entry_mark = w.root_mark();
                let entry_hasher = unsafe { new_default_hasher_via_class(w) };
                if w.has_exception() || entry_hasher.is_null() {
                    w.pop_roots_to(entry_mark);
                    return finish_scope(w, active, Ok(false));
                }
                let r_entry = w.push_root(entry_hasher);
                let mut entry_buf = Vec::new();

                let k_val = w.get_root(rk);
                match unsafe {
                    hash_structural_depth_fast(
                        w,
                        equals_iface,
                        k_val,
                        &mut entry_buf,
                        active,
                        true,
                        depth + 1,
                    )
                } {
                    Ok(true) => {}
                    other => {
                        w.pop_roots_to(entry_mark);
                        return finish_scope(w, active, other);
                    }
                }
                let v_val = w.get_root(rv_item);
                match unsafe {
                    hash_structural_depth_fast(
                        w,
                        equals_iface,
                        v_val,
                        &mut entry_buf,
                        active,
                        true,
                        depth + 1,
                    )
                } {
                    Ok(true) => {}
                    other => {
                        w.pop_roots_to(entry_mark);
                        return finish_scope(w, active, other);
                    }
                }
                if !entry_buf.is_empty() {
                    let bytes_val = w.alloc_bytes_val(&entry_buf);
                    let cur_entry = w.get_root(r_entry);
                    unsafe { write_default_hasher_via_class(w, cur_entry, bytes_val) };
                    if w.has_exception() {
                        w.pop_roots_to(entry_mark);
                        return finish_scope(w, active, Ok(false));
                    }
                }
                let h_val = unsafe { finish_default_hasher_via_class(w, w.get_root(r_entry)) };
                if w.has_exception() {
                    w.pop_roots_to(entry_mark);
                    return finish_scope(w, active, Ok(false));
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
            finish_scope(w, active, Ok(true))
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
                match unsafe {
                    hash_structural_depth_fast(
                        w,
                        equals_iface,
                        field_val,
                        buf,
                        active,
                        true,
                        depth + 1,
                    )
                } {
                    Ok(true) => {}
                    other => return finish_scope(w, active, other),
                }
            }
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::EnumVariant) => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            let type_tag = unsafe { (*ev).type_tag.raw().cast_signed() };
            let index = u64::from(unsafe { (*ev).index });
            push_framed_hash_bytes(buf, 10, &type_tag.to_le_bytes());
            buf.extend_from_slice(&index.to_le_bytes());
            finish_scope(w, active, Ok(true))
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
                match unsafe {
                    hash_structural_depth_fast(w, equals_iface, elem, buf, active, true, depth + 1)
                } {
                    Ok(true) => {}
                    other => return finish_scope(w, active, other),
                }
            }
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::RustInstance) => {
            let raw = value_as_raw_ptr(val);
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let ri_ref = unsafe { ri.as_ref() };
            let cls_ref = unsafe { ri_ref.class().as_ref() };
            let type_tag = cls_ref.type_tag().raw();
            let ri_payload = ri_ref.payload();
            let key_bits = if let Some(hash_fn) = ri_payload.vtable().and_then(|v| v.hash_fn) {
                unsafe { hash_fn(ri_payload.data().cast_const()) }
            } else {
                lazy_identity_id(ri_ref.identity_id())
            };
            let mut payload = [0u8; 16];
            payload[..8].copy_from_slice(&type_tag.to_le_bytes());
            payload[8..].copy_from_slice(&key_bits.to_le_bytes());
            push_framed_hash_bytes(buf, 12, &payload);
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::Future) => {
            let fut = value_as_raw_ptr(val).cast::<FutureObject>();
            let id = u64::from(lazy_identity_id_u32(unsafe { &(*fut).identity_id }));
            push_framed_hash_bytes(buf, 13, &id.to_le_bytes());
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::Type) => {
            let ty_obj = unsafe { &*value_as_raw_ptr(val).cast::<TypeObject>() };
            let h = hash_canonical_ty(w, &ty_obj.ty);
            push_framed_hash_bytes(buf, 14, &h.to_le_bytes());
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::RawFunction) => {
            let addr = value_as_raw_ptr(val) as usize as u64;
            push_framed_hash_bytes(buf, 15, &addr.to_le_bytes());
            finish_scope(w, active, Ok(true))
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
            finish_scope(w, active, Ok(true))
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
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::Closure) => {
            let raw = value_as_raw_ptr(val);
            let clo =
                unsafe { ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let id = lazy_identity_id(unsafe { clo.as_ref().identity_id() });
            push_framed_hash_bytes(buf, 18, &id.to_le_bytes());
            finish_scope(w, active, Ok(true))
        }
        Some(ObjectLayout::HostClosure) => {
            let raw = value_as_raw_ptr(val);
            let hc = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let handle_addr =
                ptr::from_ref::<()>(unsafe { &**hc.as_ref().handle() }) as usize as u64;
            push_framed_hash_bytes(buf, 19, &handle_addr.to_le_bytes());
            finish_scope(w, active, Ok(true))
        }
        _ => {
            w.throw_panic(RtPanic::UserPanic(
                "Value does not support structural hashing",
            ));
            finish_scope(w, active, Ok(false))
        }
    }
}
/// Resolves the first [`ImplRuleObject`] in `iface` whose `for_ty_pattern` matches
/// `lhs` AND whose single `interface_args[0]` matches `rhs` through the single
/// canonical [`crate::reflect::type_context::RuntimeTypeContext`].
pub(crate) unsafe fn resolve_binary_op_rule(
    w: &mut OSWorker,
    lhs: Value,
    rhs: Value,
    iface: ThinPtr<InterfaceObject>,
) -> Option<*const ImplRuleObject> {
    let lhs_ty = crate::reflect::value_concrete_ty(w, lhs)?;
    let rhs_ty = crate::reflect::value_concrete_ty(w, rhs)?;
    let ctx = crate::reflect::type_context::RuntimeTypeContext::from_worker(w);
    ctx.resolve_binary_op_rule(&lhs_ty, &rhs_ty, iface)
        .map(|(rule, _)| ptr::from_ref(rule))
}

/// Result of [`dispatch_binary_op_fast`]: either a completed primitive result (or thrown
/// exception) or a single-step `HOOK_STEP_TAIL_CALL` target for interface double-dispatch.
pub(crate) enum DispatchBinaryFast {
    Done(Value),
    TailCall {
        fn_ptr: *const c_void,
        lhs: Value,
        rhs: Value,
    },
}

/// Open-world double-dispatch binary operator (`baml.ops.__dispatch_binary`),
/// returning either a completed primitive value or a tail-call target.
pub(crate) unsafe fn dispatch_binary_op_fast(
    w: &mut OSWorker,
    op_ifaces: *const Option<ThinPtr<InterfaceObject>>,
    op_tag: i64,
    lhs: Value,
    rhs: Value,
) -> DispatchBinaryFast {
    let lhs = unwrap_cells(lhs).unwrap_or(lhs);
    let rhs = unwrap_cells(rhs).unwrap_or(rhs);

    // Path 1: Built-in primitive pairs (`int`, `float`, `bigint`, `string`).
    if (0..=9).contains(&op_tag) {
        if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
            let val = match op_tag {
                0 => Value::int(a.wrapping_add(b)),
                1 => Value::int(a.wrapping_sub(b)),
                2 => Value::int(a.wrapping_mul(b)),
                3 => {
                    if b == 0 {
                        w.throw_panic(RtPanic::DivisionByZero {
                            dividend: Value::int(a),
                        });
                        return DispatchBinaryFast::Done(Value::NULL);
                    }
                    Value::int(a.wrapping_div(b))
                }
                4 => {
                    if b == 0 {
                        w.throw_panic(RtPanic::DivisionByZero {
                            dividend: Value::int(a),
                        });
                        return DispatchBinaryFast::Done(Value::NULL);
                    }
                    Value::int(a.wrapping_rem(b))
                }
                5 => Value::int(a & b),
                6 => Value::int(a | b),
                7 => Value::int(a ^ b),
                8 => {
                    if b < 0 {
                        w.throw_panic(RtPanic::NegativeBitShift(&format!(
                            "negative shift count: {b}"
                        )));
                        return DispatchBinaryFast::Done(Value::NULL);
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
                        w.throw_panic(RtPanic::NegativeBitShift(&format!(
                            "negative shift count: {b}"
                        )));
                        return DispatchBinaryFast::Done(Value::NULL);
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
            return DispatchBinaryFast::Done(val);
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
            return DispatchBinaryFast::Done(Value::float(res));
        }
        let ll = unsafe { value_layout(lhs) };
        let rl = unsafe { value_layout(rhs) };
        let l_is_bi = ll == Some(ObjectLayout::BigInt);
        let r_is_bi = rl == Some(ObjectLayout::BigInt);
        if (l_is_bi && (r_is_bi || r_is_int)) || (l_is_int && r_is_bi) {
            let Some(op) = u8::try_from(op_tag).ok().and_then(BigintOp::from_u8) else {
                w.throw_panic(RtPanic::Unreachable("invalid BigintOp tag"));
                return DispatchBinaryFast::Done(Value::NULL);
            };
            return DispatchBinaryFast::Done(unsafe { eval_bigint_op(w, op, lhs, rhs) });
        }
        if op_tag == 0
            && matches!(
                ll,
                Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
            )
            && matches!(
                rl,
                Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
            )
        {
            return DispatchBinaryFast::Done(unsafe { string_concat(w, lhs, rhs) });
        }
    }

    // Path 2: Interface impl resolution for classes/enums/custom types -> single-step tail call.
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
                .and_then(ArenaOption::as_option)
                .map(|m| unsafe { m.function.as_ref().entry.as_ptr().as_ptr().cast_const() })
                .or_else(|| {
                    iface_ref
                        .methods()
                        .first()
                        .and_then(|m| m.default_fn)
                        .map(|f| unsafe { f.as_ref().entry.as_ptr().as_ptr().cast_const() })
                });
            if let Some(p) = fn_ptr {
                return DispatchBinaryFast::TailCall {
                    fn_ptr: p.cast::<c_void>(),
                    lhs,
                    rhs,
                };
            }
        }
    }

    w.throw_panic(RtPanic::UserPanic(&format!(
        "UnresolvedVirtualCall: baml.ops.__dispatch_binary(op_tag={op_tag})"
    )));
    DispatchBinaryFast::Done(Value::NULL)
}

/// The most frame type arguments a [`baml_rt_eval_type_template`] result is cached for.
const CACHED_TYPE_ARGS: usize = 8;
/// The most results a worker caches; past it the cache starts over.
const TYPE_TEMPLATE_CACHE_LIMIT: usize = 4096;

/// Evaluates a compound parametric `TyTemplate<TypeHead>` (containing `TypeArgRef`
/// or `AssociatedTypeProjection`) at `ty_idx` against the caller frame's
/// `type_args[0..ntypeargs]` using `baml_type::TyTemplate::substitute`, interning
/// the resulting [`TypeObject`] and writing it to `*out`.
///
/// The result depends only on the program's template and the types the
/// arguments are, and interning gives one `TypeObject` per type, so the worker
/// caches it by the program, the template's index and the arguments' addresses
/// (see `WorkerRuntimeHeader::type_template_cache`) and returns the same
/// object again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_eval_type_template(
    worker: *mut OSWorker,
    ty_idx: usize,
    type_args_ptr: *const Value,
    ntypeargs: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mut key = [0usize; 2 + CACHED_TYPE_ARGS];
    key[0] = w.runtime().static_program() as usize;
    key[1] = ty_idx;
    let cacheable = ntypeargs <= CACHED_TYPE_ARGS
        && (ntypeargs == 0 || !type_args_ptr.is_null())
        && (0..ntypeargs).all(|i| {
            let arg = crate::reflect::type_val_to_ptr(unsafe { *type_args_ptr.add(i) });
            arg.map(|ptr| key[2 + i] = ptr.addr().as_ptr() as usize)
                .is_some()
        });
    // `key` has room for the arguments only when the result is cacheable.
    let key = cacheable.then(|| &key[..2 + ntypeargs]);
    if let Some(key) = key
        && let Some(&ty) = w.ext.type_template_cache.get(key)
    {
        if !out.is_null() {
            unsafe { *out = type_obj_val(ty) };
        }
        return;
    }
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
    let ty = w.alloc_type(None, realized);
    if let Some(key) = key {
        let cache = &mut w.ext.type_template_cache;
        if cache.len() >= TYPE_TEMPLATE_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key.into(), ty);
    }
    if !out.is_null() {
        unsafe { *out = type_obj_val(ty) };
    }
}

#[cfg(test)]
mod borrow_drop_tests {
    use std::ptr;

    use baml_type::TyTemplate;
    use bex2_abi::{OSWorker, value_to_parts};
    use bex2_heap::{
        ArenaAlloc, PackageArenaBuilder, PackageArenaSizer, StackMaps, class_alloc_size,
    };
    use bex2_heap_types::{
        ArenaList, ArenaMap, ArenaOption, ClassField, ClassFieldAttributes, ClassKind, ClassObject,
        Object, ObjectHeaderFlags, ObjectLayout, RustPayloadKind, SharedStr, ThinPtr,
        TombstoneObject, TypeTag, Value, write_header,
    };

    use super::*;

    fn make_worker() -> Box<OSWorker> {
        OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024)
    }

    fn make_class(
        w: &OSWorker,
        name: &str,
        fields: &[&str],
        type_args: u16,
    ) -> ThinPtr<ClassObject> {
        make_class_with_drop_hook(w, name, fields, type_args, ArenaOption::None)
    }

    fn make_class_with_drop_hook(
        w: &OSWorker,
        name: &str,
        fields: &[&str],
        type_args: u16,
        drop_hook: ArenaOption<u32>,
    ) -> ThinPtr<ClassObject> {
        let cls_size = class_alloc_size(fields.len());
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_unsized_object::<ClassObject>(cls_size);
        let mut builder = PackageArenaBuilder::new(sizer.capacity());
        let raw = builder.reserve_unsized_slot(cls_size).as_ptr();
        #[allow(clippy::ptr_as_ptr)]
        let prefix =
            ptr::slice_from_raw_parts_mut(raw.cast::<TombstoneObject>(), 0) as *mut ClassObject;
        let cls_ptr = unsafe {
            write_header(raw, ObjectLayout::Class);
            (&raw mut (*prefix).field_count).write(u16::try_from(fields.len()).unwrap());
            (&raw mut (*prefix).type_args).write(type_args);
            (&raw mut (*prefix).kind).write(ClassKind::empty());
            (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(700));
            (&raw mut (*prefix).name).write(SharedStr::from(name));
            (&raw mut (*prefix).package).write(None);
            (&raw mut (*prefix).namespace_path).write(None);
            (&raw mut (*prefix).docstring).write(None);
            (&raw mut (*prefix).methods).write(ArenaMap::empty());
            (&raw mut (*prefix).drop_hook).write(drop_hook);
            (&raw mut (*prefix).tags).write(ArenaList::empty());
            (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
            let fields_ptr = (&raw mut (*prefix).fields).cast::<ClassField>();
            for (fi, &fname) in fields.iter().enumerate() {
                fields_ptr.add(fi).write(ClassField {
                    name: SharedStr::from(fname),
                    ty: TyTemplate::Unknown,
                    docstring: None,
                    attrs: ClassFieldAttributes {
                        alias: None,
                        skip: false,
                        json_rename: None,
                        json_flatten: false,
                        json_fallback: false,
                        json_omit_null: false,
                    },
                    tags: ArenaList::empty(),
                });
            }
            let ptr = ThinPtr::<ClassObject>::from_addr(NonNull::new_unchecked(raw.cast()));
            builder.register_object_drop(ptr.cast::<Object>());
            ptr
        };
        let arena = builder.finish();
        unsafe { w.heap().register_owned_arena(arena, None) };
        cls_ptr
    }

    fn call_mark_borrowed(val: Value) -> Value {
        let (h, p) = value_to_parts(val);
        let mut out = Value::NULL;
        unsafe { baml_rt_mark_borrowed(h, p, &raw mut out) };
        out
    }

    fn call_clear_borrowed(val: Value) -> Value {
        let (h, p) = value_to_parts(val);
        let mut out = Value::NULL;
        unsafe { baml_rt_clear_borrowed(h, p, &raw mut out) };
        out
    }

    fn call_is_owned(val: Value) -> bool {
        let (h, p) = value_to_parts(val);
        unsafe { baml_rt_is_owned(h, p) != 0 }
    }

    #[test]
    fn mark_borrowed_distinguishes_copy_and_non_copy() {
        let mut w = make_worker();
        let cls = make_class(&w, "Boxed", &["x"], 0);
        let unk = w.sentinels().unknown_type;

        // Immediate Copy primitives must NEVER be marked borrowed.
        for prim in [
            Value::NULL,
            Value::OMITTED,
            Value::boolean(true),
            Value::int(42),
            Value::float(3.5),
        ] {
            let marked = call_mark_borrowed(prim);
            assert!(marked.is_owned());
            assert!(call_is_owned(marked));
        }

        // Heap-allocated Copy primitives & descriptors must NEVER be marked borrowed.
        let small_str = w.alloc_string_val("hi");
        let long_str =
            w.alloc_string_val("a string definitely longer than small string inline len");
        let slice_str = unsafe { string_slice(&mut w, long_str, 2, 12) };
        let big = w.alloc_bigint_val(&[123_456]);
        let ty_val = unsafe { Value::object(bex2_abi::TAG_OBJ_TYPE, unk.cast::<Object>()) };
        let cls_val = unsafe { Value::object(bex2_abi::TAG_OBJ_GENERIC, cls.cast::<Object>()) };
        for copy_obj in [small_str, long_str, slice_str, big, ty_val, cls_val] {
            let marked = call_mark_borrowed(copy_obj);
            assert!(
                marked.is_owned(),
                "expected Copy layout {:?} to remain owned",
                unsafe { value_layout(copy_obj) }
            );
            assert!(call_is_owned(marked));
        }

        // Non-Copy heap objects & SlotRef MUST be marked borrowed and cleared back to owned.
        let inst = unsafe { w.alloc_instance_val(cls) };
        let rust_inst = w.alloc_rust_handle(None, 99_u64);
        let arr = w.alloc_array_val(0, unk);
        let map = w.alloc_map_val(0, unk, unk);
        let tup = w.alloc_tuple_val(&[(unk, Value::int(1))]);
        let bytes = w.alloc_bytes_val(&[1, 2, 3]);
        let cell = w.alloc_cell_val(Value::int(7));
        let slot_ref = w.alloc_slot_ref_val(bex2_heap_types::SLOT_REF_CELL, cell, 0, Value::NULL);
        for non_copy in [inst, rust_inst, arr, map, tup, bytes, cell, slot_ref] {
            assert!(call_is_owned(non_copy));
            let marked = call_mark_borrowed(non_copy);
            assert!(
                marked.is_borrowed(),
                "expected non-Copy layout {:?} to be marked borrowed",
                unsafe { value_layout(non_copy) }
            );
            assert!(!call_is_owned(marked));
            let cleared = call_clear_borrowed(marked);
            assert!(cleared.is_owned());
            assert!(call_is_owned(cleared));
            assert_eq!(cleared.to_words(), non_copy.to_words());
        }
    }

    #[test]
    fn value_eq_and_hash_ignore_borrowed_flag() {
        let mut w = make_worker();
        let cls = make_class(&w, "Pair", &["a", "b"], 0);
        let unk = w.sentinels().unknown_type;

        let arr = w.alloc_array_val(0, unk);
        let r_arr = w.push_root(arr);
        let cur_arr = w.get_root(r_arr);
        unsafe { array_push(&mut w, cur_arr, Value::int(10)) };
        let cur_arr = w.get_root(r_arr);
        unsafe { array_push(&mut w, cur_arr, Value::int(20)) };

        let inst = unsafe { w.alloc_instance_val(cls) };
        let r_inst = w.push_root(inst);
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_inst))) };
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*slots.add(0) }, Value::int(1));
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*slots.add(1) }, w.get_root(r_arr));

        let bytes = w.alloc_bytes_val(&[5, 6, 7]);
        let r_bytes = w.push_root(bytes);
        let tup = w.alloc_tuple_val(&[(unk, Value::int(3)), (unk, w.get_root(r_bytes))]);
        let r_tup = w.push_root(tup);

        for r in [r_arr, r_inst, r_bytes, r_tup] {
            let owned = w.get_root(r);
            let borrowed = call_mark_borrowed(owned);
            assert!(borrowed.is_borrowed());
            assert!(unsafe { value_eq(&mut w, owned, borrowed) });
            assert!(unsafe { value_eq(&mut w, borrowed, owned) });
            assert_eq!(
                unsafe { hash_value(&mut w, owned) }.unwrap(),
                unsafe { hash_value(&mut w, borrowed) }.unwrap(),
            );
        }

        // Map lookup with a borrowed key must match the entry stored under the owned key.
        let m = w.alloc_map_val(4, unk, unk);
        let r_m = w.push_root(m);
        let cur_m = w.get_root(r_m);
        let owned_key = w.get_root(r_inst);
        unsafe { map_set(&mut w, cur_m, owned_key, Value::int(777)) };
        let cur_m = w.get_root(r_m);
        let borrowed_key = call_mark_borrowed(w.get_root(r_inst));
        assert!(unsafe { map_has(&mut w, cur_m, borrowed_key) });
        let cur_m = w.get_root(r_m);
        let borrowed_key = call_mark_borrowed(w.get_root(r_inst));
        assert_eq!(
            unsafe { map_get(&mut w, cur_m, borrowed_key) }.as_int(),
            Some(777)
        );

        w.pop_roots_to(0);
    }

    #[test]
    fn field_is_owned_reads_raw_slot_borrowed_bit() {
        let mut w = make_worker();
        let cls = make_class(&w, "Holder", &["owned_f", "borrowed_f", "prim_f"], 1);
        let unk = w.sentinels().unknown_type;

        let inst = unsafe { w.alloc_instance_val(cls) };
        let r_inst = w.push_root(inst);
        let owned_arr = w.alloc_array_val(0, unk);
        let r_owned_arr = w.push_root(owned_arr);
        let borrowed_arr = call_mark_borrowed(w.alloc_array_val(0, unk));
        let r_borrowed_arr = w.push_root(borrowed_arr);

        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_inst))) };
        let ty_val = unsafe { Value::object(bex2_abi::TAG_OBJ_TYPE, unk.cast::<Object>()) };
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*slots.add(0) }, ty_val);
        w.heap().store_slot(
            w.no_gc(),
            unsafe { &*slots.add(1) },
            w.get_root(r_owned_arr),
        );
        w.heap().store_slot(
            w.no_gc(),
            unsafe { &*slots.add(2) },
            w.get_root(r_borrowed_arr),
        );
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*slots.add(3) }, Value::int(9));

        let check = |w: &mut OSWorker, name: &str| -> u64 {
            let s = w.alloc_string_val(name);
            let (oh, op) = value_to_parts(w.get_root(r_inst));
            let (nh, np) = value_to_parts(s);
            unsafe { baml_rt_field_is_owned(oh, op, nh, np) }
        };
        assert_eq!(check(&mut w, "owned_f"), 1);
        assert_eq!(check(&mut w, "borrowed_f"), 0);
        assert_eq!(check(&mut w, "prim_f"), 1);
        assert_eq!(check(&mut w, "missing"), 0);

        w.pop_roots_to(0);
    }

    #[test]
    fn deep_copy_strips_borrowed_on_root_and_nested() {
        let mut w = make_worker();
        let cls = make_class(&w, "Wrap", &["inner"], 0);
        let unk = w.sentinels().unknown_type;

        let arr = w.alloc_array_val(0, unk);
        let r_arr = w.push_root(arr);
        let cur_arr = w.get_root(r_arr);
        unsafe { array_push(&mut w, cur_arr, Value::int(5)) };

        let inst = unsafe { w.alloc_instance_val(cls) };
        let r_inst = w.push_root(inst);
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_inst))) };
        w.heap().store_slot(
            w.no_gc(),
            unsafe { &*slots.add(0) },
            call_mark_borrowed(w.get_root(r_arr)),
        );

        let borrowed_inst = call_mark_borrowed(w.get_root(r_inst));
        assert!(borrowed_inst.is_borrowed());
        let copied = unsafe { deep_copy(&mut w, borrowed_inst) };
        assert!(copied.is_owned());
        let copied_inner =
            unsafe { (*instance_slots_ptr(value_as_raw_ptr(copied)).add(0)).get_relaxed() };
        assert!(copied_inner.is_owned());

        w.pop_roots_to(0);
    }

    #[test]
    fn drop_begin_skips_borrowed_and_drop_finish_poisons_slots() {
        let mut w = make_worker();
        let cls = make_class(&w, "Res", &["x", "y"], 0);
        let inst = unsafe { w.alloc_instance_val(cls) };
        let r_inst = w.push_root(inst);
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_inst))) };
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*slots.add(0) }, Value::int(11));
        w.heap()
            .store_slot(w.no_gc(), unsafe { &*slots.add(1) }, Value::int(22));

        // Borrowed handle must not trigger drop_begin.
        let borrowed = call_mark_borrowed(w.get_root(r_inst));
        let (bh, bp) = value_to_parts(borrowed);
        assert_eq!(unsafe { baml_rt_drop_begin(bh, bp) }, 0);
        let obj_hdr = unsafe { w.get_root(r_inst).as_ptr().unwrap().as_ref() }.header();
        assert!(
            !obj_hdr
                .flags()
                .contains(ObjectHeaderFlags::DROP_HOOK_STARTED)
        );
        assert!(!obj_hdr.is_dropped());

        // Owned handle transitions DROP_HOOK_STARTED, while DROPPED stays false during teardown.
        let (oh, op) = value_to_parts(w.get_root(r_inst));
        assert_eq!(unsafe { baml_rt_drop_begin(oh, op) }, 1);
        assert!(
            obj_hdr
                .flags()
                .contains(ObjectHeaderFlags::DROP_HOOK_STARTED)
        );
        assert!(!obj_hdr.is_dropped());

        // drop_finish sets DROPPED and (in debug / verify-drops) poisons field slots with OMITTED.
        unsafe { baml_rt_drop_finish(oh, op) };
        assert!(obj_hdr.is_dropped());
        #[cfg(any(debug_assertions, feature = "verify-drops"))]
        {
            let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_inst))) };
            assert!(unsafe { (*slots.add(0)).get_relaxed() }.is_omitted());
            assert!(unsafe { (*slots.add(1)).get_relaxed() }.is_omitted());
        }

        w.pop_roots_to(0);
    }

    #[test]
    fn map_entry_at_and_array_concat_mark_non_copy_borrowed() {
        let mut worker = make_worker();
        let unk = worker.sentinels().unknown_type;
        let str_ty = worker.sentinels().string_type;
        let cls = make_class(&worker, "Ticket", &["id"], 0);

        // map_entry_at marks non-Copy value BORROWED = 1 while leaving string key owned.
        let map = worker.alloc_map_val(2, str_ty, unk);
        let r_map = worker.push_root(map);
        let key = worker.alloc_string_val("k1");
        let r_key = worker.push_root(key);
        let inst = unsafe { worker.alloc_instance_val(cls) };
        let r_inst = worker.push_root(inst);
        let mv = worker.get_root(r_map);
        let kv = worker.get_root(r_key);
        let iv = worker.get_root(r_inst);
        unsafe { map_set(&mut worker, mv, kv, iv) };

        let mv = worker.get_root(r_map);
        let entry = unsafe { map_entry_at(&mut worker, mv, 0) };
        assert!(!entry.is_null());
        let tup_slots = unsafe { bex2_abi::tuple_data_ptr(value_as_raw_ptr(entry)) };
        let entry_k = unsafe { (*tup_slots.add(0)).value };
        let entry_v = unsafe { (*tup_slots.add(1)).value };
        assert!(entry_k.is_owned(), "Copy string key must stay owned");
        assert!(
            entry_v.is_borrowed(),
            "non-Copy map value from map_entry_at must be marked BORROWED = 1"
        );

        // array_concat marks non-Copy elements BORROWED = 1 while leaving Copy elements owned.
        let lhs = worker.alloc_array_val(1, unk);
        let r_lhs = worker.push_root(lhs);
        let av = worker.get_root(r_lhs);
        let iv = worker.get_root(r_inst);
        unsafe { array_push(&mut worker, av, iv) };
        let rhs = worker.alloc_array_val(1, unk);
        let r_rhs = worker.push_root(rhs);
        let bv = worker.get_root(r_rhs);
        unsafe { array_push(&mut worker, bv, Value::int(42)) };

        let av = worker.get_root(r_lhs);
        let bv = worker.get_root(r_rhs);
        let joined = unsafe { array_concat(&mut worker, av, bv) };
        let e0 = unsafe { array_get(&mut worker, joined, 0) };
        let e1 = unsafe { array_get(&mut worker, joined, 1) };
        assert!(
            e0.is_borrowed(),
            "non-Copy element from array_concat must be marked BORROWED = 1"
        );
        assert!(
            e1.is_owned(),
            "Copy int element from array_concat must stay owned"
        );

        worker.pop_roots_to(0);
    }

    fn make_class_with_drop(w: &OSWorker, name: &str, fields: &[&str]) -> ThinPtr<ClassObject> {
        make_class_with_drop_hook(w, name, fields, 0, ArenaOption::Some(0))
    }

    fn assert_sanitizer_aborts(test_name: &str, trigger: &str, expected_stderr: &str) {
        let exe = std::env::current_exe().expect("current_exe");
        let out = std::process::Command::new(exe)
            .env("BAML_VERIFY_DROPS", "1")
            .env("BAML_SANITIZER_CHILD", trigger)
            .arg("--exact")
            .arg(test_name)
            .arg("--nocapture")
            .output()
            .expect("spawn sanitizer child");
        assert!(
            !out.status.success(),
            "expected sanitizer abort for `{trigger}`, got exit {:?}",
            out.status
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(expected_stderr),
            "expected stderr containing `{expected_stderr}` for `{trigger}`, got:\n{stderr}"
        );
    }

    #[test]
    fn drop_sanitizer_aborts_on_double_drop() {
        if std::env::var("BAML_SANITIZER_CHILD").as_deref() == Ok("double_drop") {
            let mut w = make_worker();
            let cls = make_class_with_drop(&w, "SanRes", &["x"]);
            let inst = unsafe { w.alloc_instance_val(cls) };
            let (h, p) = value_to_parts(inst);
            assert_eq!(unsafe { baml_rt_drop_begin(h, p) }, 1);
            // Second drop_begin on the same object must abort with DOUBLE DROP.
            let _ = unsafe { baml_rt_drop_begin(h, p) };
            return;
        }
        assert_sanitizer_aborts(
            "ops::borrow_drop_tests::drop_sanitizer_aborts_on_double_drop",
            "double_drop",
            "DOUBLE DROP on SanRes",
        );
    }

    #[test]
    fn drop_sanitizer_aborts_on_use_after_drop() {
        if std::env::var("BAML_SANITIZER_CHILD").as_deref() == Ok("use_after_drop") {
            let mut w = make_worker();
            let cls = make_class_with_drop(&w, "SanRes", &["x"]);
            let inst = unsafe { w.alloc_instance_val(cls) };
            let (h, p) = value_to_parts(inst);
            assert_eq!(unsafe { baml_rt_drop_begin(h, p) }, 1);
            unsafe { baml_rt_drop_finish(h, p) };
            // Accessing a dropped object must abort with USE AFTER DROP.
            unsafe { baml_rt_assert_not_dropped(h, p) };
            return;
        }
        assert_sanitizer_aborts(
            "ops::borrow_drop_tests::drop_sanitizer_aborts_on_use_after_drop",
            "use_after_drop",
            "USE AFTER DROP on SanRes",
        );
    }

    #[test]
    fn drop_sanitizer_aborts_on_missed_drop() {
        if std::env::var("BAML_SANITIZER_CHILD").as_deref() == Ok("missed_drop") {
            let mut w = make_worker();
            let cls = make_class_with_drop(&w, "SanRes", &["x"]);
            // Allocate a `baml.Drop` instance and abandon it without dropping.
            let _leaked = unsafe { w.alloc_instance_val(cls) };
            let _ = w.collect_minor(0);
            return;
        }
        assert_sanitizer_aborts(
            "ops::borrow_drop_tests::drop_sanitizer_aborts_on_missed_drop",
            "missed_drop",
            "MISSED DROP on SanRes",
        );
    }
}
