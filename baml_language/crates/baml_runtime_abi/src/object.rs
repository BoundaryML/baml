//! Self-describing `#[repr(C, align(16))]` heap objects and runtime descriptors.
//!
//! Every heap object starts with [`ObjectHeader`] at offset 0 and is 16-byte
//! aligned so embedded [`Value`] slots maintain 16-byte alignment. Flexible
//! trailing arrays are represented with zero-length `[T; 0]` fields so every
//! object is addressed by a thin pointer.
//!
//! ## Cross-Platform C-ABI Value Passing Convention
//!
//! Passing or returning a 16-byte `#[repr(C, align(16))]` struct by value across
//! `extern "C"` diverges across targets (Windows x64 MSVC uses a hidden `sret`
//! pointer and stack temporary; Linux AAPCS64 aligns 16-byte composites to even
//! registers). Therefore, EVERY `extern "C"` function and callback in this ABI:
//! - Passes scalar [`Value`] inputs as explicit `(hdr: usize, pay: usize)` scalar
//!   pairs (or via `*const Value` buffers such as [`crate::TrampolineFn`]).
//! - Returns [`Value`] results through an explicit `out: *mut Value` out-parameter.

use core::{ffi::c_void, mem::size_of};

use crate::value::{ObjectHeader, VALUE_ALIGN, Value};

/// Rounds `n` up to the next multiple of 16 bytes (panicking on overflow).
#[inline]
pub const fn align_up_16(n: usize) -> usize {
    match checked_align_up_16(n) {
        Some(v) => v,
        None => panic!("allocation size overflow in align_up_16"),
    }
}

/// Checked version of [`align_up_16`] returning `None` on overflow.
#[inline]
pub const fn checked_align_up_16(n: usize) -> Option<usize> {
    match n.checked_add(VALUE_ALIGN - 1) {
        Some(sum) => Some(sum & !(VALUE_ALIGN - 1)),
        None => None,
    }
}

/// Signature of a class cleanup hook called when an unreachable instance is reclaimed.
pub type CleanupFn = unsafe extern "C" fn(mutator: *mut c_void, obj: *mut u8);

/// Signature of a custom BAML `FromJson` hook compiled for a class.
pub type FromJsonFn =
    unsafe extern "C" fn(mutator: *mut c_void, json_hdr: usize, json_pay: usize, out: *mut Value);

/// Signature of a custom BAML `ToJson` hook compiled for a class.
pub type ToJsonFn =
    unsafe extern "C" fn(mutator: *mut c_void, inst_hdr: usize, inst_pay: usize, out: *mut Value);

/// Signature of a custom BAML `Equals` hook compiled for a class or enum.
pub type EqFn = unsafe extern "C" fn(
    mutator: *mut c_void,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    out: *mut Value,
);

/// Signature of a custom BAML `ToString` hook compiled for a class.
pub type ToStringFn =
    unsafe extern "C" fn(mutator: *mut c_void, inst_hdr: usize, inst_pay: usize, out: *mut Value);

/// Generic heap object prefix (header at offset 0, 16-byte aligned).
#[repr(C, align(16))]
pub struct Object {
    pub header: ObjectHeader,
    pub _payload: [u64; 0],
}

/// Tag `INSTANCE`: class instance with flexible `[generics ++ fields]` slots.
///
/// Total byte size is `16 + 16 * (class.generic_count + class.field_count)`.
#[repr(C, align(16))]
pub struct InstanceObject {
    pub header: ObjectHeader,
    pub class: *const ClassObject,
    /// `[generics ++ fields]`, length = `class.slot_count()`.
    pub slots: [Value; 0],
}

impl InstanceObject {
    /// Returns the total allocation size in bytes for an instance with `slot_count` slots.
    #[inline]
    pub const fn alloc_size(slot_count: usize) -> usize {
        size_of::<Self>() + slot_count * size_of::<Value>()
    }

    /// Returns a mutable pointer to slot `0` of `obj`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`InstanceObject`].
    #[inline]
    pub unsafe fn slots_ptr(obj: *mut Self) -> *mut Value {
        unsafe { (&raw mut (*obj).slots).cast::<Value>() }
    }
}

/// Static descriptor for a single field of a [`ClassObject`].
#[repr(C)]
pub struct FieldDesc {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub json_name_ptr: *const u8,
    pub json_name_len: usize,
    pub ty: *const TypeObject,
    /// Bitmask of `layout::FIELD_FLAG_*`.
    pub flags: u32,
    pub _pad: u32,
}

unsafe impl Sync for FieldDesc {}

/// Tag `CLASS`: runtime class (or enum) metadata descriptor.
///
/// Typically emitted in static `.rodata`, though the GC also handles
/// heap-allocated `ClassObject`s cleanly.
#[repr(C, align(16))]
pub struct ClassObject {
    pub header: ObjectHeader,
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub package_ptr: *const u8,
    pub package_len: usize,
    pub field_count: u32,
    pub generic_count: u32,
    pub is_enum: u8,
    pub has_cleanup: u8,
    pub is_panic: u8,
    pub json_omit_nulls: u8,
    pub _pad: u32,
    pub fields_ptr: *const FieldDesc,
    pub cleanup_fn: Option<CleanupFn>,
    pub from_json_fn: Option<FromJsonFn>,
    pub to_json_fn: Option<ToJsonFn>,
    pub eq_fn: Option<EqFn>,
    pub to_string_fn: Option<ToStringFn>,
    pub variants_ptr: *const *const EnumVariantObject,
    pub variant_count: usize,
}

unsafe impl Sync for ClassObject {}

impl ClassObject {
    /// Total number of 16-byte [`Value`] slots in an instance (`generics + fields`).
    #[inline]
    pub const fn slot_count(&self) -> usize {
        (self.generic_count as usize) + (self.field_count as usize)
    }
}

/// Tag `ENUM_VARIANT`: single enum variant object.
///
/// `enum_class` sits at offset 8, matching [`InstanceObject::class`].
#[repr(C, align(16))]
pub struct EnumVariantObject {
    pub header: ObjectHeader,
    pub enum_class: *const ClassObject,
    pub discriminant: u32,
    pub _pad: u32,
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub json_name_ptr: *const u8,
    pub json_name_len: usize,
}

unsafe impl Sync for EnumVariantObject {}

/// Tag `STRING`: immutable UTF-8 string with inline bytes.
///
/// Bits `32..58` of `header` cache a 27-bit hash (0 = uncomputed) or hold the
/// live slice counter during GC slice settling.
#[repr(C, align(16))]
pub struct StringObject {
    pub header: ObjectHeader,
    pub byte_len: usize,
    /// Inline UTF-8 bytes of length `byte_len`, zero-padded to a 16-byte boundary.
    pub data: [u8; 0],
}

impl StringObject {
    /// Returns the total 16-byte-aligned allocation size for a string of `byte_len` bytes.
    #[inline]
    pub const fn alloc_size(byte_len: usize) -> usize {
        align_up_16(size_of::<Self>() + byte_len)
    }

    /// Returns a pointer to the first UTF-8 byte.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`StringObject`].
    #[inline]
    pub unsafe fn data_ptr(obj: *const Self) -> *const u8 {
        unsafe { (&raw const (*obj).data).cast::<u8>() }
    }

    /// Returns a mutable pointer to the first UTF-8 byte.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`StringObject`].
    #[inline]
    pub unsafe fn data_ptr_mut(obj: *mut Self) -> *mut u8 {
        unsafe { (&raw mut (*obj).data).cast::<u8>() }
    }
}

/// Tag `STRING_SLICE`: substring view into a [`StringObject`].
///
/// Does not pin an otherwise-unreachable parent string across GC; the
/// collector's `settle_slices` pass flattens orphan slices into `StringObject`s
/// when cheaper than keeping the parent alive.
#[repr(C, align(16))]
pub struct StringSliceObject {
    pub header: ObjectHeader,
    pub parent: *mut StringObject,
    pub byte_offset: usize,
    pub byte_len: usize,
}

/// Tag `ARRAY`: growable array handle whose elements live in [`ArrayStorageObject`].
#[repr(C, align(16))]
pub struct ArrayObject {
    pub header: ObjectHeader,
    pub len: usize,
    pub cap: usize,
    pub elem_ty: *const TypeObject,
    pub storage: *mut ArrayStorageObject,
    pub _pad: usize,
}

/// Tag `ARRAY_STORAGE`: backing element buffer for an [`ArrayObject`].
#[repr(C, align(16))]
pub struct ArrayStorageObject {
    pub header: ObjectHeader,
    pub cap: usize,
    /// Inline [`Value`] elements, length = `cap`.
    pub data: [Value; 0],
}

impl ArrayStorageObject {
    /// Returns the total allocation size in bytes for `cap` elements.
    #[inline]
    pub const fn alloc_size(cap: usize) -> usize {
        size_of::<Self>() + cap * size_of::<Value>()
    }

    /// Returns a mutable pointer to element `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`ArrayStorageObject`].
    #[inline]
    pub unsafe fn data_ptr(obj: *mut Self) -> *mut Value {
        unsafe { (&raw mut (*obj).data).cast::<Value>() }
    }
}

/// Single insertion-order entry inside [`MapEntriesObject`].
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct MapEntry {
    pub key: Value,
    pub val: Value,
    /// `1` when occupied, `0` when deleted (tombstone) or unused.
    pub occupied: u64,
    /// Cached key hash (avoids rehashing on map growth).
    pub hash: u64,
}

/// Tag `MAP`: insertion-ordered hash map.
#[repr(C, align(16))]
pub struct MapObject {
    pub header: ObjectHeader,
    /// Number of live (occupied) entries.
    pub len: usize,
    /// High-water mark of used slots in `entries` (live + tombstones).
    pub used: usize,
    /// Capacity of `entries`.
    pub cap: usize,
    pub key_ty: *const TypeObject,
    pub val_ty: *const TypeObject,
    pub entries: *mut MapEntriesObject,
    pub index: *mut MapIndexObject,
}

/// Tag `MAP_ENTRIES`: dense insertion-order array of [`MapEntry`] records.
#[repr(C, align(16))]
pub struct MapEntriesObject {
    pub header: ObjectHeader,
    pub cap: usize,
    /// Inline [`MapEntry`] slots, length = `cap`.
    pub entries: [MapEntry; 0],
}

impl MapEntriesObject {
    /// Returns the total allocation size in bytes for `cap` map entries.
    #[inline]
    pub const fn alloc_size(cap: usize) -> usize {
        size_of::<Self>() + cap * size_of::<MapEntry>()
    }

    /// Returns a mutable pointer to entry `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`MapEntriesObject`].
    #[inline]
    pub unsafe fn entries_ptr(obj: *mut Self) -> *mut MapEntry {
        unsafe { (&raw mut (*obj).entries).cast::<MapEntry>() }
    }
}

/// Tag `MAP_INDEX`: open-addressed hash index mapping hash buckets to entry indices.
#[repr(C, align(16))]
pub struct MapIndexObject {
    pub header: ObjectHeader,
    /// Number of hash buckets: either `0` (empty) or a power of two `>= 2`.
    /// The probe bitmask is `bucket_count - 1` when `bucket_count > 0`.
    pub bucket_count: usize,
    /// Inline `i32` buckets (`-1` empty, `-2` tombstone, `>= 0` entry index).
    pub buckets: [i32; 0],
}

impl MapIndexObject {
    /// Returns the total 16-byte-aligned allocation size for `bucket_count` buckets.
    #[inline]
    pub const fn alloc_size(bucket_count: usize) -> usize {
        align_up_16(size_of::<Self>() + bucket_count * size_of::<i32>())
    }

    /// Returns a mutable pointer to bucket `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`MapIndexObject`].
    #[inline]
    pub unsafe fn buckets_ptr(obj: *mut Self) -> *mut i32 {
        unsafe { (&raw mut (*obj).buckets).cast::<i32>() }
    }
}

/// Tag `BYTES`: `uint8array` handle pointing at packed byte storage.
#[repr(C, align(16))]
pub struct BytesObject {
    pub header: ObjectHeader,
    pub len: usize,
    pub cap: usize,
    pub storage: *mut BytesStorageObject,
}

/// Tag `BYTES_STORAGE`: packed byte buffer for [`BytesObject`].
#[repr(C, align(16))]
pub struct BytesStorageObject {
    pub header: ObjectHeader,
    pub cap: usize,
    /// Inline bytes of length `cap`, zero-padded to a 16-byte boundary.
    pub data: [u8; 0],
}

impl BytesStorageObject {
    /// Returns the total 16-byte-aligned allocation size for `cap` bytes.
    #[inline]
    pub const fn alloc_size(cap: usize) -> usize {
        align_up_16(size_of::<Self>() + cap)
    }

    /// Returns a mutable pointer to byte `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`BytesStorageObject`].
    #[inline]
    pub unsafe fn data_ptr(obj: *mut Self) -> *mut u8 {
        unsafe { (&raw mut (*obj).data).cast::<u8>() }
    }
}

/// Tag `CELL`: mutable capture cell holding a single uniform [`Value`].
#[repr(C, align(16))]
pub struct CellObject {
    pub header: ObjectHeader,
    pub _pad: usize,
    pub value: Value,
}

/// Tag `TUPLE`: fixed-length tuple of [`Value`] slots.
#[repr(C, align(16))]
pub struct TupleObject {
    pub header: ObjectHeader,
    pub len: usize,
    /// Inline [`Value`] elements, length = `len`.
    pub slots: [Value; 0],
}

impl TupleObject {
    /// Returns the total allocation size in bytes for `len` tuple elements.
    #[inline]
    pub const fn alloc_size(len: usize) -> usize {
        size_of::<Self>() + len * size_of::<Value>()
    }

    /// Returns a mutable pointer to element `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`TupleObject`].
    #[inline]
    pub unsafe fn slots_ptr(obj: *mut Self) -> *mut Value {
        unsafe { (&raw mut (*obj).slots).cast::<Value>() }
    }
}

/// Tag `CLOSURE`: callable closure with captured [`Value`] slots.
///
/// `fn_ptr` is at offset 8 and `captures` starts at offset 32, matching `memory.md`.
#[repr(C, align(16))]
pub struct ClosureObject {
    pub header: ObjectHeader,
    pub fn_ptr: *const u8,
    pub frame_ptr: *const u8,
    pub capture_count: usize,
    /// Inline [`Value`] captures, length = `capture_count`.
    pub captures: [Value; 0],
}

impl ClosureObject {
    /// Returns the total allocation size in bytes for `capture_count` captures.
    #[inline]
    pub const fn alloc_size(capture_count: usize) -> usize {
        size_of::<Self>() + capture_count * size_of::<Value>()
    }

    /// Returns a mutable pointer to capture `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`ClosureObject`].
    #[inline]
    pub unsafe fn captures_ptr(obj: *mut Self) -> *mut Value {
        unsafe { (&raw mut (*obj).captures).cast::<Value>() }
    }
}

/// Tag `BOUND_METHOD`: callable bound to a receiver [`Value`].
///
/// `fn_ptr` is at offset 8, matching all other callables.
#[repr(C, align(16))]
pub struct BoundMethodObject {
    pub header: ObjectHeader,
    pub fn_ptr: *const u8,
    pub receiver: Value,
}

/// Tag `RAW_FUNCTION`: static/first-class function object.
///
/// `fn_ptr` is at offset 8, matching all other callables.
#[repr(C, align(16))]
pub struct RawFunctionObject {
    pub header: ObjectHeader,
    pub fn_ptr: *const u8,
    pub name_ptr: *const u8,
    pub name_len: usize,
}

unsafe impl Sync for RawFunctionObject {}

/// Tag `REALIZED_FUNCTION`: generic function instantiated with concrete type arguments.
///
/// `fn_ptr` is at offset 8, matching all other callables.
#[repr(C, align(16))]
pub struct RealizedFunctionObject {
    pub header: ObjectHeader,
    pub fn_ptr: *const u8,
    pub raw_fn: *const RawFunctionObject,
    pub type_arg_count: usize,
    /// Inline `*const TypeObject` pointers, length = `type_arg_count`.
    pub type_args: [*const TypeObject; 0],
}

impl RealizedFunctionObject {
    /// Returns the total 16-byte-aligned allocation size for `type_arg_count` type arguments.
    #[inline]
    pub const fn alloc_size(type_arg_count: usize) -> usize {
        align_up_16(size_of::<Self>() + type_arg_count * size_of::<*const TypeObject>())
    }

    /// Returns a mutable pointer to type argument `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`RealizedFunctionObject`].
    #[inline]
    pub unsafe fn type_args_ptr(obj: *mut Self) -> *mut *const TypeObject {
        unsafe { (&raw mut (*obj).type_args).cast::<*const TypeObject>() }
    }
}

/// Tag `HOST_CLOSURE`: callable backed by a host/foreign callback and opaque handle.
///
/// `fn_ptr` is at offset 8, matching all other callables.
#[repr(C, align(16))]
pub struct HostClosureObject {
    pub header: ObjectHeader,
    pub fn_ptr: *const u8,
    pub drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    pub data: *mut c_void,
}

/// Tag `RUST_INSTANCE`: host/Rust-backed class instance with optional type arguments.
#[repr(C, align(16))]
pub struct RustInstanceObject {
    pub header: ObjectHeader,
    pub class: *const ClassObject,
    pub data: *mut c_void,
    pub drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    pub generic_count: usize,
    pub _pad: usize,
    /// Inline `*const TypeObject` pointers, length = `generic_count`.
    pub generics: [*const TypeObject; 0],
}

impl RustInstanceObject {
    /// Returns the total 16-byte-aligned allocation size for `generic_count` type arguments.
    #[inline]
    pub const fn alloc_size(generic_count: usize) -> usize {
        align_up_16(size_of::<Self>() + generic_count * size_of::<*const TypeObject>())
    }

    /// Returns a mutable pointer to generic argument `0`.
    ///
    /// # Safety
    /// `obj` must point to a valid, properly aligned [`RustInstanceObject`].
    #[inline]
    pub unsafe fn generics_ptr(obj: *mut Self) -> *mut *const TypeObject {
        unsafe { (&raw mut (*obj).generics).cast::<*const TypeObject>() }
    }
}

/// Tag `ENUM`: standalone enum descriptor object (distinct from `CLASS` when emitted separately).
#[repr(C, align(16))]
pub struct EnumObject {
    pub header: ObjectHeader,
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub package_ptr: *const u8,
    pub package_len: usize,
    pub variants_ptr: *const *const EnumVariantObject,
    pub variant_count: usize,
    pub _pad: usize,
}

unsafe impl Sync for EnumObject {}

/// Static `implement Interface for Type` rule descriptor for open-world dispatch.
#[repr(C)]
pub struct ImplRuleDesc {
    /// Non-null when this rule targets a concrete `ClassObject` (or enum).
    pub for_class: *const ClassObject,
    /// Target type descriptor (used for primitives, arrays, maps, or generic patterns).
    pub for_ty: *const TypeObject,
    /// Method function pointers indexed by interface method index; null falls back to default.
    pub methods_ptr: *const *const u8,
    pub method_count: usize,
    /// Instance slot index for each interface field index.
    pub field_offsets_ptr: *const u32,
    pub field_count: usize,
}

unsafe impl Sync for ImplRuleDesc {}

/// Tag `INTERFACE`: interface descriptor with open-world implementation rules.
#[repr(C, align(16))]
pub struct InterfaceObject {
    pub header: ObjectHeader,
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub method_count: u32,
    pub field_count: u32,
    pub default_methods_ptr: *const *const u8,
    pub rules_ptr: *const ImplRuleDesc,
    pub rule_count: usize,
}

unsafe impl Sync for InterfaceObject {}

/// Discriminant for [`TypeObject`].
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    Null = 0,
    Bool = 1,
    Int = 2,
    Float = 3,
    String = 4,
    Bytes = 5,
    Bigint = 6,
    Class = 7,
    Enum = 8,
    Interface = 9,
    Array = 10,
    Map = 11,
    Tuple = 12,
    Optional = 13,
    Union = 14,
    LiteralInt = 15,
    LiteralBool = 16,
    LiteralString = 17,
    LiteralFloat = 18,
    Function = 19,
    Future = 20,
    Unknown = 21,
    Never = 22,
    Type = 23,
}

/// Tag `TYPE`: runtime type descriptor used for `is`, JSON encode/decode, and CLI parsing.
///
/// Layout conventions for `args_ptr`/`args_len` and `literal_*`:
/// - `Array` / `Optional` / `Future`: `args = [inner_ty]`
/// - `Map`: `args = [key_ty, val_ty]`
/// - `Tuple` / `Union`: `args = [member_0, ...]`
/// - `Class` / `Enum`: `class` is the [`ClassObject`]; `args` holds optional generic args
/// - `Interface`: `interface` is the [`InterfaceObject`]; `args` holds optional generic args
/// - `LiteralInt`: `literal_payload = i64 as usize`
/// - `LiteralBool`: `literal_payload = 0 | 1`
/// - `LiteralFloat`: `literal_payload = f64::to_bits() as usize`
/// - `LiteralString`: `literal_payload = ptr as usize`, `literal_tag = byte_len`
#[repr(C, align(16))]
pub struct TypeObject {
    pub header: ObjectHeader,
    pub kind: TypeKind,
    pub _pad: u32,
    pub class: *const ClassObject,
    pub interface: *const InterfaceObject,
    pub args_ptr: *const *const TypeObject,
    pub args_len: usize,
    pub literal_tag: usize,
    pub literal_payload: usize,
}

unsafe impl Sync for TypeObject {}

/// Tag `FUTURE`: async task future holding settlement state and result value.
#[repr(C, align(16))]
pub struct FutureObject {
    pub header: ObjectHeader,
    /// `0` pending, `1` ready, `2` error, `3` cancelled.
    pub state: u64,
    pub value: Value,
    pub task: *mut c_void,
    pub _pad: usize,
}

/// Tag `BIGINT`: arbitrary-precision integer with inline 64-bit limbs.
#[repr(C, align(16))]
pub struct BigintObject {
    pub header: ObjectHeader,
    pub limb_count: u64,
    pub limbs: [u64; 0],
}

impl BigintObject {
    /// Returns the total 16-byte-aligned allocation size for `limb_count` limbs.
    #[inline]
    pub const fn alloc_size(limb_count: usize) -> usize {
        align_up_16(size_of::<Self>() + limb_count * size_of::<u64>())
    }
}

/// Tag `OWNED`: heap-managed handle to a Rust/foreign resource with a drop hook.
#[repr(C, align(16))]
pub struct OwnedObject {
    pub header: ObjectHeader,
    pub drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    pub data: *mut c_void,
    pub _pad: usize,
}

/// Tag `PLAIN`: inline `Copy` native data without pointers or a destructor.
#[repr(C, align(16))]
pub struct PlainObject {
    pub header: ObjectHeader,
    pub words: u64,
    pub data: [u64; 0],
}

impl PlainObject {
    /// Returns the total 16-byte-aligned allocation size for `words` 64-bit words.
    #[inline]
    pub const fn alloc_size(words: usize) -> usize {
        align_up_16(size_of::<Self>() + words * size_of::<u64>())
    }
}

/// Tag `PACKAGE`: runtime package descriptor.
#[repr(C, align(16))]
pub struct PackageObject {
    pub header: ObjectHeader,
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub _pad: usize,
}

unsafe impl Sync for PackageObject {}

/// Linked anchor segment pushed onto the stack by every C->BAML entry stub
/// (`TrampolineFn`, `ProgramInitFn`, and class hook adapters).
///
/// Each segment records the entry stub's own frame pointer as `stop_fp` so GC
/// stack walking terminates cleanly without ever dereferencing Rust frames, and
/// links via `prev` so re-entrant BAML -> Rust -> BAML callbacks preserve outer
/// compiled frames across moving Cheney GC cycles.
#[repr(C)]
pub struct AnchorSegment {
    /// Previous enclosing C->BAML anchor segment (null at outermost entry).
    pub prev: *mut AnchorSegment,
    /// Frame pointer of the C->BAML entry stub bounding this segment's walk.
    pub stop_fp: usize,
    /// Saved compiled frame `sp` at the most recent runtime call in this segment.
    pub anchor_sp: usize,
    /// Saved compiled return address `pc` at the most recent runtime call.
    pub anchor_pc: usize,
    /// Saved compiled frame pointer `fp` at the most recent runtime call.
    pub anchor_fp: usize,
}

/// Fixed `#[repr(C)]` ABI prefix of the runtime `Mutator`.
///
/// Pinned in a callee-saved register (`x21` on `aarch64`, `r15` on `x86_64`) so
/// compiled code performs inline bump allocation via offsets `0` and `8` and
/// stack-limit checks via offset `16`.
#[repr(C, align(16))]
pub struct MutatorHeader {
    /// Next free byte in the active semi-space (offset 0).
    pub alloc_ptr: *mut u8,
    /// Exclusive end of the active semi-space (offset 8).
    pub alloc_limit: *mut u8,
    /// Stack overflow check threshold (offset 16).
    pub stack_limit: *mut u8,
    /// Head of the linked list of active C->BAML [`AnchorSegment`] frames (offset 24).
    pub anchor_head: *mut AnchorSegment,
    /// Base pointer to the program's global `Value` slots (offset 32).
    pub globals_ptr: *mut Value,
    /// Number of global `Value` slots (offset 40).
    pub globals_len: usize,
    /// Active thrown exception value (offset 48).
    pub thrown_value: Value,
    /// Optional context / stack-trace value attached to the exception (offset 64).
    pub thrown_context: Value,
    /// Non-zero when an uncaught exception is pending (offset 80).
    pub has_exception: u64,
    pub _pad: u64,
}
