//! C-ABI runtime structures, linker symbols, export tables, `baml pack`
//! dispatch tables, exception unwind tables, class hook signatures, and
//! open-world [`Value`] / [`ObjectLayout`] helpers.

use core::{
    ffi::c_void,
    mem::{offset_of, size_of},
    ptr,
};

pub use bex2_heap::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SIZE, ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, AnchorSegment,
    ROOT_IS_VALUE, STACK_MAP_VALUE, instance_alloc_size, instance_to_value, rust_instance_to_value,
    truncate_class_tag, truncate_enum_tag,
};
use bex2_heap_types::{
    ClassObject, EnumVariantObject, InstanceObject, Object, ObjectLayout, Ref, RustInstanceObject,
    SmolStringObject, StringObject, StringSliceObject, ThinPtr, TruncatedTypeTag, TypeObject,
    Value, ValueHeaderFlags,
};

// ============================================================================
// Exported Linker Symbols
// ============================================================================

/// Exported symbol name for the [`ExportTable`] descriptor.
pub const EXPORT_TABLE_SYMBOL: &str = "baml_export_table";

/// Exported symbol name for the [`PackDispatch`] descriptor.
pub const PACK_DISPATCH_SYMBOL: &str = "baml_pack_dispatch";

/// Exported symbol name for the GC stack-maps table.
pub const STACK_MAPS_SYMBOL: &str = "baml_stack_maps";

/// Exported symbol name for the exception [`UnwindTable`].
pub const UNWIND_TABLE_SYMBOL: &str = "baml_unwind_table";

/// Exported symbol name for the program's global `$init` routine.
pub const PROGRAM_INIT_SYMBOL: &str = "baml_program_init";

/// Exported symbol name for the program's global slot count (`usize`).
pub const GLOBAL_COUNT_SYMBOL: &str = "baml_global_count";

/// Exported symbol name for the Borsh-encoded [`crate::StaticProgramMetadata`] blob.
pub const STATIC_META_SYMBOL: &str = "__baml_static_meta";

/// Exported symbol name for the table of compiled function pointers referenced by static metadata.
pub const STATIC_FN_PTRS_SYMBOL: &str = "__baml_static_fn_ptrs";

/// Exported symbol name for the writable [`crate::StaticRuntimeTables`] struct.
pub const STATIC_TABLES_SYMBOL: &str = "__baml_static_tables";

// ============================================================================
// ABI Versions & Pack Modes
// ============================================================================

/// Current ABI version written into [`ExportTable::version`].
pub const EXPORT_TABLE_VERSION: u32 = 2;

/// `PackDispatch::mode` for library builds (no CLI entry point).
pub const PACK_MODE_LIBRARY: u32 = 0;

/// `PackDispatch::mode` for single-target packed executables (`targets[0]`).
pub const PACK_MODE_SINGLE: u32 = 1;

/// `PackDispatch::mode` for multi-subcommand packed executables (`argv[1]` selects target).
pub const PACK_MODE_SUBCOMMANDS: u32 = 2;

/// Pending state sentinel in [`bex2_heap_types::FutureObject::state`] when no waiters are queued.
pub const FUTURE_PENDING: u64 = 0;

// ============================================================================
// Entry-Point & Class Hook Function Signatures
// ============================================================================

/// Uniform C-ABI out-pointer trampoline for every exported and virtually
/// dispatched BAML function.
pub type TrampolineFn = unsafe extern "C" fn(
    worker: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
    type_args: *const Value,
    ntypeargs: usize,
);

/// Program global initialization routine called once before invoking user entrypoints.
pub type ProgramInitFn = unsafe extern "C" fn(worker: *mut c_void);

/// Compiled unary C-ABI class hook adapter (`FromJson`, `ToJson`, `ToString`).
pub type UnaryHookFn =
    unsafe extern "C" fn(worker: *mut c_void, arg_hdr: usize, arg_pay: usize, out: *mut Value);

pub type FromJsonFn = UnaryHookFn;
pub type ToJsonFn = UnaryHookFn;
pub type ToStringFn = UnaryHookFn;

/// Compiled binary C-ABI class hook adapter (`Equals`).
pub type EqFn = unsafe extern "C" fn(
    worker: *mut c_void,
    a_hdr: usize,
    a_pay: usize,
    b_hdr: usize,
    b_pay: usize,
    out: *mut Value,
);

/// Compiled C-ABI hash hook adapter (`baml.Hash.hash(self, state)`).
///
/// Shares the exact two-argument calling convention of [`EqFn`]:
/// `(worker, self_hdr, self_pay, hasher_hdr, hasher_pay, out)`.
pub type HashFn = EqFn;

/// Compiled C-ABI cleanup hook adapter (`ClassObject::cleanup`).
pub type CleanupFn = unsafe extern "C" fn(worker: *mut c_void, instance_ptr: *mut u8);

/// Reserved method names in [`ClassObject::methods`] for compiled C-ABI hook adapters.
pub const CLASS_HOOK_FROM_JSON: &str = "$hook.from_json";
pub const CLASS_HOOK_TO_JSON: &str = "$hook.to_json";
pub const CLASS_HOOK_EQ: &str = "$hook.eq";
pub const CLASS_HOOK_HASH: &str = "$hook.hash";
pub const CLASS_HOOK_TO_STRING: &str = "$hook.to_string";
pub const CLASS_HOOK_CLEANUP: &str = "$hook.cleanup";

/// Looks up a compiled C-ABI hook entry point by reserved method name in
/// `cls.methods()`, returning its raw non-null code pointer.
///
/// # Safety
/// `cls` must live in a valid, live [`bex2_heap_types::PackageArena`].
#[inline]
pub unsafe fn lookup_class_hook_ptr(cls: Ref<'_, ClassObject>, name: &str) -> Option<*const u8> {
    let methods = unsafe { cls.methods().as_slice_unchecked() };
    for (mname, fn_ptr) in methods {
        if &**mname == name {
            return Some(unsafe { fn_ptr.as_ref().entry.as_ptr().as_ptr().cast_const() });
        }
    }
    None
}

/// Looks up the compiled [`FromJsonFn`] hook on `cls`, if present.
#[inline]
pub unsafe fn lookup_class_from_json(cls: Ref<'_, ClassObject>) -> Option<FromJsonFn> {
    let p = unsafe { lookup_class_hook_ptr(cls, CLASS_HOOK_FROM_JSON)? };
    Some(unsafe { core::mem::transmute::<*const u8, FromJsonFn>(p) })
}

/// Looks up the compiled [`ToJsonFn`] hook on `cls`, if present.
#[inline]
pub unsafe fn lookup_class_to_json(cls: Ref<'_, ClassObject>) -> Option<ToJsonFn> {
    let p = unsafe { lookup_class_hook_ptr(cls, CLASS_HOOK_TO_JSON)? };
    Some(unsafe { core::mem::transmute::<*const u8, ToJsonFn>(p) })
}

/// Looks up the compiled [`EqFn`] hook on `cls`, if present.
#[inline]
pub unsafe fn lookup_class_eq(cls: Ref<'_, ClassObject>) -> Option<EqFn> {
    let p = unsafe { lookup_class_hook_ptr(cls, CLASS_HOOK_EQ)? };
    Some(unsafe { core::mem::transmute::<*const u8, EqFn>(p) })
}

/// Looks up the compiled [`HashFn`] hook on `cls`, if present.
#[inline]
pub unsafe fn lookup_class_hash(cls: Ref<'_, ClassObject>) -> Option<HashFn> {
    let p = unsafe { lookup_class_hook_ptr(cls, CLASS_HOOK_HASH)? };
    Some(unsafe { core::mem::transmute::<*const u8, HashFn>(p) })
}

/// Looks up the compiled [`ToStringFn`] hook on `cls`, if present.
#[inline]
pub unsafe fn lookup_class_to_string(cls: Ref<'_, ClassObject>) -> Option<ToStringFn> {
    let p = unsafe { lookup_class_hook_ptr(cls, CLASS_HOOK_TO_STRING)? };
    Some(unsafe { core::mem::transmute::<*const u8, ToStringFn>(p) })
}

/// Looks up the compiled [`CleanupFn`] hook at `method_idx` in `cls.methods()`.
#[inline]
pub unsafe fn lookup_class_cleanup(
    cls: Ref<'_, ClassObject>,
    method_idx: u32,
) -> Option<CleanupFn> {
    let methods = unsafe { cls.methods().as_slice_unchecked() };
    let (_, fn_ptr) = methods.get(method_idx as usize)?;
    let p = unsafe { fn_ptr.as_ref().entry.as_ptr().as_ptr().cast_const() };
    Some(unsafe { core::mem::transmute::<*const u8, CleanupFn>(p) })
}

// ============================================================================
// Open-World TruncatedTypeTag Builtin Tags & Value Helpers
// ============================================================================

/// Builtin heap object [`TruncatedTypeTag`]s (`> TAG_OMITTED (4)` and `< CLASS_BASE (100)`).
///
/// Used when constructing [`Value`]s for built-in heap layouts. Runtime type
/// inspection always dispatches on `val.is_object()` + [`ObjectHeader::layout`]
/// (and `InstanceObject::type_tag` / `EnumVariantObject::type_tag` for nominal types).
pub const TAG_OBJ_STRING: TruncatedTypeTag = TruncatedTypeTag::from_raw(7);
pub const TAG_OBJ_ARRAY: TruncatedTypeTag = TruncatedTypeTag::from_raw(8);
pub const TAG_OBJ_MAP: TruncatedTypeTag = TruncatedTypeTag::from_raw(9);
pub const TAG_OBJ_BYTES: TruncatedTypeTag = TruncatedTypeTag::from_raw(10);
pub const TAG_OBJ_BIGINT: TruncatedTypeTag = TruncatedTypeTag::from_raw(11);
pub const TAG_OBJ_TUPLE: TruncatedTypeTag = TruncatedTypeTag::from_raw(12);
pub const TAG_OBJ_FUTURE: TruncatedTypeTag = TruncatedTypeTag::from_raw(13);
pub const TAG_OBJ_FUNCTION: TruncatedTypeTag = TruncatedTypeTag::from_raw(14);
pub const TAG_OBJ_TYPE: TruncatedTypeTag = TruncatedTypeTag::from_raw(15);
pub const TAG_OBJ_CELL: TruncatedTypeTag = TruncatedTypeTag::from_raw(16);
pub const TAG_OBJ_GENERIC: TruncatedTypeTag = TruncatedTypeTag::from_raw(17);

/// Bitmask of the 32-bit [`TruncatedTypeTag`] inside the 64-bit `Value` header word.
pub const TYPE_ID_MASK: u64 = 0xFFFF_FFFF;
const _: () =
    assert!((Value::int(0).to_words()[0] & TYPE_ID_MASK) == TruncatedTypeTag::INT.raw() as u64);
const _: () = assert!((Value::NULL.with_panic().to_words()[0] & TYPE_ID_MASK) == 0);

/// Bitmask of [`ValueHeaderFlags::IS_PANIC`] inside the 64-bit `Value` header word.
pub const PANIC_BIT: u64 = (ValueHeaderFlags::IS_PANIC.bits() as u64) << 56;
const _: () = assert!(Value::NULL.with_panic().to_words()[0] == PANIC_BIT);

/// Reconstructs a [`Value`] from its `(header, payload)` register pair.
#[inline]
pub const fn value_from_parts(header: usize, payload: usize) -> Value {
    unsafe { Value::from_words([header as u64, payload as u64]) }
}

/// Splits a [`Value`] into its `(header, payload)` register pair.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub const fn value_to_parts(val: Value) -> (usize, usize) {
    let [h, p] = val.to_words();
    (h as usize, p as usize)
}

/// Returns the raw 64-bit payload word of `val`.
#[inline]
pub const fn value_raw_payload(val: Value) -> u64 {
    val.to_words()[1]
}

/// Returns the raw object pointer of `val`, or null if `val` is an immediate.
#[inline]
pub fn value_as_raw_ptr(val: Value) -> *mut u8 {
    val.as_ptr()
        .map_or(ptr::null_mut(), |p| p.addr().as_ptr().cast::<u8>())
}

/// Returns the [`ObjectLayout`] of `val` if it points to a live heap object, or
/// `None` if `val` is an immediate (`null`, `bool`, `int`, `float`, `omitted`).
///
/// # Safety
/// If `val.is_object()`, its payload must point to a live heap object.
#[inline]
pub unsafe fn value_layout(val: Value) -> Option<ObjectLayout> {
    let obj = val.as_ptr()?;
    Some(unsafe { obj.as_ref().layout() })
}

/// Wraps a live [`EnumVariantObject`] pointer into a [`Value`] with its
/// truncated enum tag.
#[inline]
pub unsafe fn enum_variant_to_value(ev: ThinPtr<EnumVariantObject>) -> Value {
    let tag = truncate_enum_tag(unsafe { ev.as_ref().type_tag });
    unsafe { Value::object(tag, ev.cast::<Object>()) }
}

/// Wraps ANY live [`ThinPtr<Object>`] into a [`Value`] by inspecting its
/// [`ObjectHeader::layout`] and applying the appropriate [`TruncatedTypeTag`]
/// (and `IS_PANIC` for panic-class instances).
#[inline]
pub unsafe fn object_to_value(obj: ThinPtr<Object>) -> Value {
    let layout = unsafe { obj.as_ref().layout() };
    match layout {
        ObjectLayout::Instance => unsafe { instance_to_value(obj.cast::<InstanceObject>()) },
        ObjectLayout::RustInstance => unsafe {
            rust_instance_to_value(obj.cast::<RustInstanceObject>())
        },
        ObjectLayout::EnumVariant => unsafe {
            enum_variant_to_value(obj.cast::<EnumVariantObject>())
        },
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => unsafe {
            Value::object(TAG_OBJ_STRING, obj)
        },
        ObjectLayout::Array => unsafe { Value::object(TAG_OBJ_ARRAY, obj) },
        ObjectLayout::Map => unsafe { Value::object(TAG_OBJ_MAP, obj) },
        ObjectLayout::Bytes => unsafe { Value::object(TAG_OBJ_BYTES, obj) },
        ObjectLayout::BigInt => unsafe { Value::object(TAG_OBJ_BIGINT, obj) },
        ObjectLayout::Tuple => unsafe { Value::object(TAG_OBJ_TUPLE, obj) },
        ObjectLayout::Future => unsafe { Value::object(TAG_OBJ_FUTURE, obj) },
        ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::HostClosure => unsafe { Value::object(TAG_OBJ_FUNCTION, obj) },
        ObjectLayout::Type => unsafe { Value::object(TAG_OBJ_TYPE, obj) },
        ObjectLayout::Cell => unsafe { Value::object(TAG_OBJ_CELL, obj) },
        _ => unsafe { Value::object(TAG_OBJ_GENERIC, obj) },
    }
}

/// Non-zero 32-bit FNV-1a hash (maps hash `0` to `1` so `0` always denotes empty/unset).
#[inline]
pub const fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    if h == 0 { 1 } else { h }
}

/// Returns a raw pointer to the first [`bex2_heap_types::SharedValue`] slot of an [`bex2_heap_types::ArrayStorageObject`].
#[inline]
pub const unsafe fn array_storage_data_ptr(raw: *mut u8) -> *mut bex2_heap_types::SharedValue {
    unsafe { raw.add(bex2_heap::ARRAY_STORAGE_DATA_OFFSET).cast() }
}

/// Lifetime-bound [`bex2_heap::NoGc`] view of an [`bex2_heap_types::ArrayStorageObject`]'s
/// element slice (`0..len`). Because the returned slice borrows `'h` from `NoGc<'h>`,
/// Rust's borrow checker forbids calling any `&mut Mutator` allocator or GC while
/// this slice is live.
#[inline]
pub unsafe fn array_storage_data(
    _no_gc: bex2_heap::NoGc<'_>,
    raw: *const u8,
    len: usize,
) -> &[bex2_heap_types::SharedValue] {
    let ptr = unsafe { raw.add(bex2_heap::ARRAY_STORAGE_DATA_OFFSET).cast() };
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Returns a raw pointer to the first [`bex2_heap_types::SharedValue`] slot of an [`InstanceObject`].
#[inline]
pub const unsafe fn instance_slots_ptr(raw: *mut u8) -> *mut bex2_heap_types::SharedValue {
    unsafe { raw.add(bex2_heap::INSTANCE_SLOTS_OFFSET).cast() }
}

/// Lifetime-bound [`bex2_heap::NoGc`] view of an [`InstanceObject`]'s `[type_args ++ fields]`
/// slot slice. Holding this slice statically prevents any allocation or GC on the mutator.
#[inline]
pub unsafe fn instance_slots(
    _no_gc: bex2_heap::NoGc<'_>,
    raw: *const u8,
) -> &[bex2_heap_types::SharedValue] {
    let inst = unsafe {
        ThinPtr::<InstanceObject>::from_addr(ptr::NonNull::new_unchecked(raw.cast_mut().cast()))
            .as_ref()
    };
    let total = usize::from(*inst.type_args()) + usize::from(*inst.fields());
    let ptr = unsafe { raw.add(bex2_heap::INSTANCE_SLOTS_OFFSET).cast() };
    unsafe { std::slice::from_raw_parts(ptr, total) }
}

/// Returns a raw pointer to the first [`bex2_heap_types::MapRecord`] of a [`bex2_heap_types::MapEntriesObject`].
#[inline]
pub const unsafe fn map_entries_records_ptr(raw: *mut u8) -> *mut bex2_heap_types::MapRecord {
    unsafe { raw.add(bex2_heap::MAP_ENTRIES_RECORDS_OFFSET).cast() }
}

/// Lifetime-bound [`bex2_heap::NoGc`] view of a [`bex2_heap_types::MapEntriesObject`]'s
/// record slice (`0..len`). Holding this slice statically prevents any allocation or GC.
#[inline]
pub unsafe fn map_entries_records(
    _no_gc: bex2_heap::NoGc<'_>,
    raw: *const u8,
    len: usize,
) -> &[bex2_heap_types::MapRecord] {
    let ptr = unsafe { raw.add(bex2_heap::MAP_ENTRIES_RECORDS_OFFSET).cast() };
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Returns a raw pointer to the first `u64` slot of a [`bex2_heap_types::MapIndexObject`].
#[inline]
pub const unsafe fn map_index_slots_ptr(raw: *mut u8) -> *mut u64 {
    unsafe { raw.add(bex2_heap::MAP_INDEX_SLOTS_OFFSET).cast() }
}

/// Returns a raw pointer to the trailing `[u32; capacity]` hash array of a [`bex2_heap_types::MapEntriesObject`].
#[inline]
pub const unsafe fn map_entries_hashes_ptr_raw(raw: *mut u8, capacity: usize) -> *mut u32 {
    unsafe {
        raw.add(bex2_heap::map_entries_hashes_offset(capacity))
            .cast()
    }
}

/// Returns a raw pointer to the first [`bex2_heap_types::TupleSlot`] of a [`bex2_heap_types::TupleObject`].
#[inline]
pub const unsafe fn tuple_data_ptr(raw: *mut u8) -> *mut bex2_heap_types::TupleSlot {
    unsafe { raw.add(bex2_heap::TUPLE_DATA_OFFSET).cast() }
}

/// Returns a raw pointer to the first `u64` limb of a [`bex2_heap_types::BigIntObject`].
#[inline]
pub const unsafe fn bigint_limbs_ptr(raw: *mut u8) -> *mut u64 {
    unsafe { raw.add(bex2_heap::BIGINT_LIMBS_OFFSET).cast() }
}

/// Returns a raw pointer to the first [`bex2_heap_types::ClosureCapture`] of a [`bex2_heap_types::ClosureObject`].
#[inline]
pub const unsafe fn closure_captures_ptr(raw: *mut u8) -> *mut bex2_heap_types::ClosureCapture {
    unsafe { raw.add(bex2_heap::CLOSURE_CAPTURES_OFFSET).cast() }
}

/// Returns a raw pointer to the first type-arg slot of a [`bex2_heap_types::BoundMethodObject`].
#[inline]
pub const unsafe fn bound_method_type_args_ptr(raw: *mut u8) -> *mut ThinPtr<TypeObject> {
    unsafe { raw.add(bex2_heap::BOUND_METHOD_TYPE_ARGS_OFFSET).cast() }
}

/// Reads the UTF-8 `&str` of a [`SmolStringObject`].
#[inline]
pub fn smol_string_as_str(s: &SmolStringObject) -> &str {
    let len = usize::from(s.len).min(SmolStringObject::MAX_LEN);
    unsafe { core::str::from_utf8_unchecked(&s.text[..len]) }
}

/// Reads the UTF-8 `&str` of a [`StringObject`].
#[inline]
pub fn string_object_as_str(s: &StringObject) -> &str {
    s.text.as_deref().unwrap_or("")
}

/// Reads the UTF-8 `&str` of a [`StringSliceObject`].
#[inline]
pub fn string_slice_as_str(ss: &StringSliceObject) -> &str {
    let full = ss.text.as_deref().unwrap_or("");
    let start = ss.offset as usize;
    let end = start.saturating_add(ss.byte_len as usize);
    full.get(start..end).unwrap_or("")
}

// ============================================================================
// Export Table, Pack Dispatch & Unwind Table
// ============================================================================

/// Descriptor for a single parameter of an [`ExportedFunc`].
#[repr(C)]
#[expect(clippy::pub_underscore_fields)]
pub struct ExportedParam {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub ty: *const TypeObject,
    /// `1` if the parameter has a default expression and accepts `Value::OMITTED`.
    pub has_default: u8,
    pub _pad: [u8; 7],
}

// SAFETY: export tables are immutable after startup initialization.
unsafe impl Sync for ExportedParam {}

/// Descriptor for a single exported BAML function.
#[repr(C)]
pub struct ExportedFunc {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub doc_ptr: *const u8,
    pub doc_len: usize,
    pub trampoline: TrampolineFn,
    pub params_ptr: *const ExportedParam,
    pub param_count: usize,
    pub return_ty: *const TypeObject,
    /// The declared throws type (`unknown` when the source wrote no
    /// `throws` clause on a function type; inferred for a declaration).
    pub throws_ty: *const TypeObject,
}

// SAFETY: export tables are immutable after startup initialization.
unsafe impl Sync for ExportedFunc {}

/// Descriptor for a named exported BAML type.
#[repr(C)]
pub struct ExportedType {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub ty: *const TypeObject,
}

// SAFETY: export tables are immutable after startup initialization.
unsafe impl Sync for ExportedType {}

/// Descriptor for a program global slot.
#[repr(C)]
pub struct ExportedGlobal {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub slot_index: usize,
    pub ty: *const TypeObject,
}

// SAFETY: export tables are immutable after startup initialization.
unsafe impl Sync for ExportedGlobal {}

/// Root export table emitted under [`EXPORT_TABLE_SYMBOL`].
#[repr(C)]
#[expect(clippy::pub_underscore_fields)]
pub struct ExportTable {
    pub version: u32,
    pub _pad: u32,
    pub funcs_ptr: *const ExportedFunc,
    pub func_count: usize,
    pub types_ptr: *const ExportedType,
    pub type_count: usize,
    pub globals_ptr: *const ExportedGlobal,
    pub global_count: usize,
}

// SAFETY: export tables are immutable after startup initialization.
unsafe impl Sync for ExportTable {}

/// Mapping from a CLI subcommand name to an index in [`ExportTable::funcs_ptr`].
#[repr(C)]
pub struct PackTarget {
    pub subcommand_ptr: *const u8,
    pub subcommand_len: usize,
    pub func_index: usize,
}

// SAFETY: pack dispatch tables live in read-only static memory.
unsafe impl Sync for PackTarget {}

/// Dispatch metadata emitted under [`PACK_DISPATCH_SYMBOL`] for packed executables.
#[repr(C)]
#[expect(clippy::pub_underscore_fields)]
pub struct PackDispatch {
    /// One of [`PACK_MODE_LIBRARY`], [`PACK_MODE_SINGLE`], or [`PACK_MODE_SUBCOMMANDS`].
    pub mode: u32,
    pub _pad: u32,
    pub program_name_ptr: *const u8,
    pub program_name_len: usize,
    pub targets_ptr: *const PackTarget,
    pub target_count: usize,
}

// SAFETY: pack dispatch tables live in read-only static memory.
unsafe impl Sync for PackDispatch {}

/// Single call-site exception handler entry in [`UnwindTable`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnwindEntry {
    /// Return address immediately following a potentially-throwing call site.
    pub call_ret_pc: usize,
    /// Landing-pad address inside the same function.
    pub handler_pc: usize,
}

/// Sorted call-site unwind table emitted under [`UNWIND_TABLE_SYMBOL`].
#[repr(C)]
pub struct UnwindTable {
    pub entries_ptr: *const UnwindEntry,
    pub entry_count: usize,
}

// SAFETY: unwind tables live in read-only static memory.
unsafe impl Sync for UnwindTable {}

// ============================================================================
// Pinned Export / Pack / Unwind Table Offsets
// ============================================================================

pub const EXPORTED_PARAM_NAME_PTR_OFFSET: usize = offset_of!(ExportedParam, name_ptr);
pub const EXPORTED_PARAM_NAME_LEN_OFFSET: usize = offset_of!(ExportedParam, name_len);
pub const EXPORTED_PARAM_TY_OFFSET: usize = offset_of!(ExportedParam, ty);
pub const EXPORTED_PARAM_HAS_DEFAULT_OFFSET: usize = offset_of!(ExportedParam, has_default);
pub const EXPORTED_PARAM_SIZE: usize = size_of::<ExportedParam>();

const _: () = assert!(EXPORTED_PARAM_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_PARAM_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_PARAM_TY_OFFSET == 16);
const _: () = assert!(EXPORTED_PARAM_HAS_DEFAULT_OFFSET == 24);
const _: () = assert!(EXPORTED_PARAM_SIZE == 32);

pub const EXPORTED_FUNC_NAME_PTR_OFFSET: usize = offset_of!(ExportedFunc, name_ptr);
pub const EXPORTED_FUNC_NAME_LEN_OFFSET: usize = offset_of!(ExportedFunc, name_len);
pub const EXPORTED_FUNC_DOC_PTR_OFFSET: usize = offset_of!(ExportedFunc, doc_ptr);
pub const EXPORTED_FUNC_DOC_LEN_OFFSET: usize = offset_of!(ExportedFunc, doc_len);
pub const EXPORTED_FUNC_TRAMPOLINE_OFFSET: usize = offset_of!(ExportedFunc, trampoline);
pub const EXPORTED_FUNC_PARAMS_PTR_OFFSET: usize = offset_of!(ExportedFunc, params_ptr);
pub const EXPORTED_FUNC_PARAM_COUNT_OFFSET: usize = offset_of!(ExportedFunc, param_count);
pub const EXPORTED_FUNC_RETURN_TY_OFFSET: usize = offset_of!(ExportedFunc, return_ty);
pub const EXPORTED_FUNC_THROWS_TY_OFFSET: usize = offset_of!(ExportedFunc, throws_ty);
pub const EXPORTED_FUNC_SIZE: usize = size_of::<ExportedFunc>();

const _: () = assert!(EXPORTED_FUNC_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_FUNC_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_FUNC_DOC_PTR_OFFSET == 16);
const _: () = assert!(EXPORTED_FUNC_DOC_LEN_OFFSET == 24);
const _: () = assert!(EXPORTED_FUNC_TRAMPOLINE_OFFSET == 32);
const _: () = assert!(EXPORTED_FUNC_PARAMS_PTR_OFFSET == 40);
const _: () = assert!(EXPORTED_FUNC_PARAM_COUNT_OFFSET == 48);
const _: () = assert!(EXPORTED_FUNC_RETURN_TY_OFFSET == 56);
const _: () = assert!(EXPORTED_FUNC_THROWS_TY_OFFSET == 64);
const _: () = assert!(EXPORTED_FUNC_SIZE == 72);

pub const EXPORTED_TYPE_NAME_PTR_OFFSET: usize = offset_of!(ExportedType, name_ptr);
pub const EXPORTED_TYPE_NAME_LEN_OFFSET: usize = offset_of!(ExportedType, name_len);
pub const EXPORTED_TYPE_TY_OFFSET: usize = offset_of!(ExportedType, ty);
pub const EXPORTED_TYPE_SIZE: usize = size_of::<ExportedType>();

const _: () = assert!(EXPORTED_TYPE_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_TYPE_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_TYPE_TY_OFFSET == 16);
const _: () = assert!(EXPORTED_TYPE_SIZE == 24);

pub const EXPORTED_GLOBAL_NAME_PTR_OFFSET: usize = offset_of!(ExportedGlobal, name_ptr);
pub const EXPORTED_GLOBAL_NAME_LEN_OFFSET: usize = offset_of!(ExportedGlobal, name_len);
pub const EXPORTED_GLOBAL_SLOT_INDEX_OFFSET: usize = offset_of!(ExportedGlobal, slot_index);
pub const EXPORTED_GLOBAL_TY_OFFSET: usize = offset_of!(ExportedGlobal, ty);
pub const EXPORTED_GLOBAL_SIZE: usize = size_of::<ExportedGlobal>();

const _: () = assert!(EXPORTED_GLOBAL_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_GLOBAL_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_GLOBAL_SLOT_INDEX_OFFSET == 16);
const _: () = assert!(EXPORTED_GLOBAL_TY_OFFSET == 24);
const _: () = assert!(EXPORTED_GLOBAL_SIZE == 32);

pub const EXPORT_TABLE_VERSION_OFFSET: usize = offset_of!(ExportTable, version);
pub const EXPORT_TABLE_FUNCS_PTR_OFFSET: usize = offset_of!(ExportTable, funcs_ptr);
pub const EXPORT_TABLE_FUNC_COUNT_OFFSET: usize = offset_of!(ExportTable, func_count);
pub const EXPORT_TABLE_TYPES_PTR_OFFSET: usize = offset_of!(ExportTable, types_ptr);
pub const EXPORT_TABLE_TYPE_COUNT_OFFSET: usize = offset_of!(ExportTable, type_count);
pub const EXPORT_TABLE_GLOBALS_PTR_OFFSET: usize = offset_of!(ExportTable, globals_ptr);
pub const EXPORT_TABLE_GLOBAL_COUNT_OFFSET: usize = offset_of!(ExportTable, global_count);
pub const EXPORT_TABLE_SIZE: usize = size_of::<ExportTable>();

const _: () = assert!(EXPORT_TABLE_VERSION_OFFSET == 0);
const _: () = assert!(EXPORT_TABLE_FUNCS_PTR_OFFSET == 8);
const _: () = assert!(EXPORT_TABLE_FUNC_COUNT_OFFSET == 16);
const _: () = assert!(EXPORT_TABLE_TYPES_PTR_OFFSET == 24);
const _: () = assert!(EXPORT_TABLE_TYPE_COUNT_OFFSET == 32);
const _: () = assert!(EXPORT_TABLE_GLOBALS_PTR_OFFSET == 40);
const _: () = assert!(EXPORT_TABLE_GLOBAL_COUNT_OFFSET == 48);
const _: () = assert!(EXPORT_TABLE_SIZE == 56);

pub const PACK_TARGET_SUBCOMMAND_PTR_OFFSET: usize = offset_of!(PackTarget, subcommand_ptr);
pub const PACK_TARGET_SUBCOMMAND_LEN_OFFSET: usize = offset_of!(PackTarget, subcommand_len);
pub const PACK_TARGET_FUNC_INDEX_OFFSET: usize = offset_of!(PackTarget, func_index);
pub const PACK_TARGET_SIZE: usize = size_of::<PackTarget>();

const _: () = assert!(PACK_TARGET_SUBCOMMAND_PTR_OFFSET == 0);
const _: () = assert!(PACK_TARGET_SUBCOMMAND_LEN_OFFSET == 8);
const _: () = assert!(PACK_TARGET_FUNC_INDEX_OFFSET == 16);
const _: () = assert!(PACK_TARGET_SIZE == 24);

pub const PACK_DISPATCH_MODE_OFFSET: usize = offset_of!(PackDispatch, mode);
pub const PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET: usize = offset_of!(PackDispatch, program_name_ptr);
pub const PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET: usize = offset_of!(PackDispatch, program_name_len);
pub const PACK_DISPATCH_TARGETS_PTR_OFFSET: usize = offset_of!(PackDispatch, targets_ptr);
pub const PACK_DISPATCH_TARGET_COUNT_OFFSET: usize = offset_of!(PackDispatch, target_count);
pub const PACK_DISPATCH_SIZE: usize = size_of::<PackDispatch>();

const _: () = assert!(PACK_DISPATCH_MODE_OFFSET == 0);
const _: () = assert!(PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET == 8);
const _: () = assert!(PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET == 16);
const _: () = assert!(PACK_DISPATCH_TARGETS_PTR_OFFSET == 24);
const _: () = assert!(PACK_DISPATCH_TARGET_COUNT_OFFSET == 32);
const _: () = assert!(PACK_DISPATCH_SIZE == 40);

pub const UNWIND_ENTRY_CALL_RET_PC_OFFSET: usize = offset_of!(UnwindEntry, call_ret_pc);
pub const UNWIND_ENTRY_HANDLER_PC_OFFSET: usize = offset_of!(UnwindEntry, handler_pc);
pub const UNWIND_ENTRY_SIZE: usize = size_of::<UnwindEntry>();

const _: () = assert!(UNWIND_ENTRY_CALL_RET_PC_OFFSET == 0);
const _: () = assert!(UNWIND_ENTRY_HANDLER_PC_OFFSET == 8);
const _: () = assert!(UNWIND_ENTRY_SIZE == 16);

pub const UNWIND_TABLE_ENTRIES_PTR_OFFSET: usize = offset_of!(UnwindTable, entries_ptr);
pub const UNWIND_TABLE_ENTRY_COUNT_OFFSET: usize = offset_of!(UnwindTable, entry_count);
pub const UNWIND_TABLE_SIZE: usize = size_of::<UnwindTable>();

const _: () = assert!(UNWIND_TABLE_ENTRIES_PTR_OFFSET == 0);
const _: () = assert!(UNWIND_TABLE_ENTRY_COUNT_OFFSET == 8);
const _: () = assert!(UNWIND_TABLE_SIZE == 16);
