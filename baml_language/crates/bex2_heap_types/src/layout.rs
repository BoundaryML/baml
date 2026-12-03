//! Compile-time pinned byte sizes, alignments, field offsets, and ABI bit flags.
//!
//! Cranelift codegen and `bex2_*` crates all consume these constants. Every
//! constant is verified by a `const _: () = assert!(...);` against the exact
//! `#[repr(C)]` struct definitions in [`crate::object`] and [`crate::value`].

use core::mem::{align_of, offset_of, size_of};

use crate::{
    object::{
        AnchorSegment, ArrayObject, ArrayStorageObject, BigintObject, BoundMethodObject,
        BytesObject, CellObject, ClassObject, ClosureObject, EnumObject, EnumVariantObject,
        ExternalStringObject, FieldDesc, FutureObject, HostClosureObject, ImplRuleDesc,
        InstanceObject, InterfaceObject, MapEntriesObject, MapEntry, MapIndexObject, MapObject,
        OSWorkerHeader, Object, OwnedObject, PackageObject, PlainObject, RawFunctionObject,
        RealizedFunctionObject, RustInstanceObject, StringObject, StringSliceObject, TupleObject,
        TypeObject,
    },
    value::{VALUE_ALIGN, VALUE_SIZE, Value},
};

// ============================================================================
// GC & runtime sentinel flags
// ============================================================================

/// Bit 0 of a stack-map slot offset: clear = 8-byte pointer word, set = 16-byte [`Value`].
pub const STACK_MAP_VALUE: usize = 1;

/// Bit 0 of a registered runtime root slot address: clear = `*mut *mut u8`, set = `*mut Value`.
pub const ROOT_IS_VALUE: usize = 1;

/// Empty bucket marker in [`MapIndexObject::buckets`].
pub const MAP_BUCKET_EMPTY: i32 = -1;

/// Deleted (tombstone) bucket marker in [`MapIndexObject::buckets`].
pub const MAP_BUCKET_TOMBSTONE: i32 = -2;

/// [`FutureObject::state`] values and flag masks.
pub const FUTURE_PENDING: u64 = 0;
pub const FUTURE_READY: u64 = 1;
pub const FUTURE_ERROR: u64 = 2;
pub const FUTURE_CANCELLED: u64 = 3;
/// Mask for the 2-bit settlement state inside [`FutureObject::state`].
pub const FUTURE_STATE_MASK: u64 = 0b11;
/// Bit 2 of [`FutureObject::state`]: set once a caller has observed settlement via `await`.
pub const FUTURE_OBSERVED_BIT: u64 = 1 << 2;
/// Sentinel written into [`FutureObject::waiters`] once the future settles.
pub const FUTURE_WAITERS_CLOSED: usize = 1;

/// [`FieldDesc::flags`] bitmask values.
pub const FIELD_FLAG_OPTIONAL: u32 = 1 << 0;
pub const FIELD_FLAG_SKIP: u32 = 1 << 1;
pub const FIELD_FLAG_FLATTEN: u32 = 1 << 2;
pub const FIELD_FLAG_FALLBACK: u32 = 1 << 3;
pub const FIELD_FLAG_JSON_OMIT_NULL: u32 = 1 << 4;

/// [`OSWorkerHeader::safepoint_state`] base states and hold flag.
pub const SAFEPOINT_RUNNING_BAML: u32 = 0;
pub const SAFEPOINT_IN_NATIVE: u32 = 1;
pub const SAFEPOINT_AT_SAFEPOINT: u32 = 2;
pub const SAFEPOINT_IDLE: u32 = 3;
pub const SAFEPOINT_STW_HOLD: u32 = 1 << 3;

// ============================================================================
// Value offsets
// ============================================================================

pub const VALUE_HEADER_OFFSET: usize = offset_of!(Value, header);
pub const VALUE_PAYLOAD_OFFSET: usize = offset_of!(Value, payload);

const _: () = assert!(VALUE_HEADER_OFFSET == 0);
const _: () = assert!(VALUE_PAYLOAD_OFFSET == 8);
const _: () = assert!(size_of::<Value>() == VALUE_SIZE);
const _: () = assert!(align_of::<Value>() == VALUE_ALIGN);

// ============================================================================
// Object base
// ============================================================================

pub const OBJECT_HEADER_OFFSET: usize = offset_of!(Object, header);
pub const OBJECT_SIZE: usize = size_of::<Object>();

const _: () = assert!(OBJECT_HEADER_OFFSET == 0);
const _: () = assert!(OBJECT_SIZE == 16);
const _: () = assert!(align_of::<Object>() == 16);

// ============================================================================
// InstanceObject
// ============================================================================

pub const INSTANCE_HEADER_OFFSET: usize = offset_of!(InstanceObject, header);
pub const INSTANCE_CLASS_OFFSET: usize = offset_of!(InstanceObject, class);
pub const INSTANCE_SLOTS_OFFSET: usize = offset_of!(InstanceObject, slots);
pub const INSTANCE_BASE_SIZE: usize = size_of::<InstanceObject>();

const _: () = assert!(INSTANCE_HEADER_OFFSET == 0);
const _: () = assert!(INSTANCE_CLASS_OFFSET == 8);
const _: () = assert!(INSTANCE_SLOTS_OFFSET == 16);
const _: () = assert!(INSTANCE_BASE_SIZE == 16);
const _: () = assert!(align_of::<InstanceObject>() == 16);

// ============================================================================
// FieldDesc & ClassObject & EnumVariantObject
// ============================================================================

pub const FIELD_DESC_NAME_PTR_OFFSET: usize = offset_of!(FieldDesc, name_ptr);
pub const FIELD_DESC_NAME_LEN_OFFSET: usize = offset_of!(FieldDesc, name_len);
pub const FIELD_DESC_JSON_NAME_PTR_OFFSET: usize = offset_of!(FieldDesc, json_name_ptr);
pub const FIELD_DESC_JSON_NAME_LEN_OFFSET: usize = offset_of!(FieldDesc, json_name_len);
pub const FIELD_DESC_TY_OFFSET: usize = offset_of!(FieldDesc, ty);
pub const FIELD_DESC_FLAGS_OFFSET: usize = offset_of!(FieldDesc, flags);
pub const FIELD_DESC_SIZE: usize = size_of::<FieldDesc>();

const _: () = assert!(FIELD_DESC_NAME_PTR_OFFSET == 0);
const _: () = assert!(FIELD_DESC_NAME_LEN_OFFSET == 8);
const _: () = assert!(FIELD_DESC_JSON_NAME_PTR_OFFSET == 16);
const _: () = assert!(FIELD_DESC_JSON_NAME_LEN_OFFSET == 24);
const _: () = assert!(FIELD_DESC_TY_OFFSET == 32);
const _: () = assert!(FIELD_DESC_FLAGS_OFFSET == 40);
const _: () = assert!(FIELD_DESC_SIZE == 48);

pub const CLASS_HEADER_OFFSET: usize = offset_of!(ClassObject, header);
pub const CLASS_NAME_PTR_OFFSET: usize = offset_of!(ClassObject, name_ptr);
pub const CLASS_NAME_LEN_OFFSET: usize = offset_of!(ClassObject, name_len);
pub const CLASS_PACKAGE_PTR_OFFSET: usize = offset_of!(ClassObject, package_ptr);
pub const CLASS_PACKAGE_LEN_OFFSET: usize = offset_of!(ClassObject, package_len);
pub const CLASS_FIELD_COUNT_OFFSET: usize = offset_of!(ClassObject, field_count);
pub const CLASS_GENERIC_COUNT_OFFSET: usize = offset_of!(ClassObject, generic_count);
pub const CLASS_IS_ENUM_OFFSET: usize = offset_of!(ClassObject, is_enum);
pub const CLASS_HAS_CLEANUP_OFFSET: usize = offset_of!(ClassObject, has_cleanup);
pub const CLASS_IS_PANIC_OFFSET: usize = offset_of!(ClassObject, is_panic);
pub const CLASS_JSON_OMIT_NULLS_OFFSET: usize = offset_of!(ClassObject, json_omit_nulls);
pub const CLASS_FIELDS_PTR_OFFSET: usize = offset_of!(ClassObject, fields_ptr);
pub const CLASS_CLEANUP_FN_OFFSET: usize = offset_of!(ClassObject, cleanup_fn);
pub const CLASS_FROM_JSON_FN_OFFSET: usize = offset_of!(ClassObject, from_json_fn);
pub const CLASS_TO_JSON_FN_OFFSET: usize = offset_of!(ClassObject, to_json_fn);
pub const CLASS_EQ_FN_OFFSET: usize = offset_of!(ClassObject, eq_fn);
pub const CLASS_TO_STRING_FN_OFFSET: usize = offset_of!(ClassObject, to_string_fn);
pub const CLASS_VARIANTS_PTR_OFFSET: usize = offset_of!(ClassObject, variants_ptr);
pub const CLASS_VARIANT_COUNT_OFFSET: usize = offset_of!(ClassObject, variant_count);
pub const CLASS_SIZE: usize = size_of::<ClassObject>();

const _: () = assert!(CLASS_HEADER_OFFSET == 0);
const _: () = assert!(CLASS_NAME_PTR_OFFSET == 8);
const _: () = assert!(CLASS_NAME_LEN_OFFSET == 16);
const _: () = assert!(CLASS_PACKAGE_PTR_OFFSET == 24);
const _: () = assert!(CLASS_PACKAGE_LEN_OFFSET == 32);
const _: () = assert!(CLASS_FIELD_COUNT_OFFSET == 40);
const _: () = assert!(CLASS_GENERIC_COUNT_OFFSET == 44);
const _: () = assert!(CLASS_IS_ENUM_OFFSET == 48);
const _: () = assert!(CLASS_HAS_CLEANUP_OFFSET == 49);
const _: () = assert!(CLASS_IS_PANIC_OFFSET == 50);
const _: () = assert!(CLASS_JSON_OMIT_NULLS_OFFSET == 51);
const _: () = assert!(CLASS_FIELDS_PTR_OFFSET == 56);
const _: () = assert!(CLASS_CLEANUP_FN_OFFSET == 64);
const _: () = assert!(CLASS_FROM_JSON_FN_OFFSET == 72);
const _: () = assert!(CLASS_TO_JSON_FN_OFFSET == 80);
const _: () = assert!(CLASS_EQ_FN_OFFSET == 88);
const _: () = assert!(CLASS_TO_STRING_FN_OFFSET == 96);
const _: () = assert!(CLASS_VARIANTS_PTR_OFFSET == 104);
const _: () = assert!(CLASS_VARIANT_COUNT_OFFSET == 112);
const _: () = assert!(CLASS_SIZE == 128);
const _: () = assert!(align_of::<ClassObject>() == 16);

pub const ENUM_VARIANT_HEADER_OFFSET: usize = offset_of!(EnumVariantObject, header);
pub const ENUM_VARIANT_CLASS_OFFSET: usize = offset_of!(EnumVariantObject, enum_class);
pub const ENUM_VARIANT_DISCRIMINANT_OFFSET: usize = offset_of!(EnumVariantObject, discriminant);
pub const ENUM_VARIANT_NAME_PTR_OFFSET: usize = offset_of!(EnumVariantObject, name_ptr);
pub const ENUM_VARIANT_NAME_LEN_OFFSET: usize = offset_of!(EnumVariantObject, name_len);
pub const ENUM_VARIANT_JSON_NAME_PTR_OFFSET: usize = offset_of!(EnumVariantObject, json_name_ptr);
pub const ENUM_VARIANT_JSON_NAME_LEN_OFFSET: usize = offset_of!(EnumVariantObject, json_name_len);
pub const ENUM_VARIANT_SIZE: usize = size_of::<EnumVariantObject>();

const _: () = assert!(ENUM_VARIANT_HEADER_OFFSET == 0);
const _: () = assert!(ENUM_VARIANT_CLASS_OFFSET == 8);
const _: () = assert!(ENUM_VARIANT_DISCRIMINANT_OFFSET == 16);
const _: () = assert!(ENUM_VARIANT_NAME_PTR_OFFSET == 24);
const _: () = assert!(ENUM_VARIANT_NAME_LEN_OFFSET == 32);
const _: () = assert!(ENUM_VARIANT_JSON_NAME_PTR_OFFSET == 40);
const _: () = assert!(ENUM_VARIANT_JSON_NAME_LEN_OFFSET == 48);
const _: () = assert!(ENUM_VARIANT_SIZE == 64);
const _: () = assert!(align_of::<EnumVariantObject>() == 16);

// ============================================================================
// StringObject, ExternalStringObject & StringSliceObject
// ============================================================================

pub const STRING_HEADER_OFFSET: usize = offset_of!(StringObject, header);
pub const STRING_BYTE_LEN_OFFSET: usize = offset_of!(StringObject, byte_len);
pub const STRING_DATA_OFFSET: usize = offset_of!(StringObject, data);
pub const STRING_BASE_SIZE: usize = size_of::<StringObject>();

const _: () = assert!(STRING_HEADER_OFFSET == 0);
const _: () = assert!(STRING_BYTE_LEN_OFFSET == 8);
const _: () = assert!(STRING_DATA_OFFSET == 16);
const _: () = assert!(STRING_BASE_SIZE == 16);
const _: () = assert!(align_of::<StringObject>() == 16);

pub const EXTERNAL_STRING_HEADER_OFFSET: usize = offset_of!(ExternalStringObject, header);
pub const EXTERNAL_STRING_BYTE_LEN_OFFSET: usize = offset_of!(ExternalStringObject, byte_len);
pub const EXTERNAL_STRING_DATA_PTR_OFFSET: usize = offset_of!(ExternalStringObject, data_ptr);
pub const EXTERNAL_STRING_BACKING_OFFSET: usize = offset_of!(ExternalStringObject, backing);
pub const EXTERNAL_STRING_SIZE: usize = size_of::<ExternalStringObject>();

const _: () = assert!(EXTERNAL_STRING_HEADER_OFFSET == 0);
const _: () = assert!(EXTERNAL_STRING_BYTE_LEN_OFFSET == 8);
const _: () = assert!(EXTERNAL_STRING_BYTE_LEN_OFFSET == STRING_BYTE_LEN_OFFSET);
const _: () = assert!(EXTERNAL_STRING_DATA_PTR_OFFSET == 16);
const _: () = assert!(EXTERNAL_STRING_BACKING_OFFSET == 24);
const _: () = assert!(EXTERNAL_STRING_SIZE == 32);
const _: () = assert!(align_of::<ExternalStringObject>() == 16);

pub const STRING_SLICE_HEADER_OFFSET: usize = offset_of!(StringSliceObject, header);
pub const STRING_SLICE_PARENT_OFFSET: usize = offset_of!(StringSliceObject, parent);
pub const STRING_SLICE_BYTE_OFFSET_OFFSET: usize = offset_of!(StringSliceObject, byte_offset);
pub const STRING_SLICE_BYTE_LEN_OFFSET: usize = offset_of!(StringSliceObject, byte_len);
pub const STRING_SLICE_SIZE: usize = size_of::<StringSliceObject>();

const _: () = assert!(STRING_SLICE_HEADER_OFFSET == 0);
const _: () = assert!(STRING_SLICE_PARENT_OFFSET == 8);
const _: () = assert!(STRING_SLICE_BYTE_OFFSET_OFFSET == 16);
const _: () = assert!(STRING_SLICE_BYTE_LEN_OFFSET == 24);
const _: () = assert!(STRING_SLICE_SIZE == 32);
const _: () = assert!(align_of::<StringSliceObject>() == 16);

// ============================================================================
// ArrayObject & ArrayStorageObject
// ============================================================================

pub const ARRAY_HEADER_OFFSET: usize = offset_of!(ArrayObject, header);
pub const ARRAY_ELEM_TY_OFFSET: usize = offset_of!(ArrayObject, elem_ty);
pub const ARRAY_LEN_OFFSET: usize = offset_of!(ArrayObject, len);
pub const ARRAY_STORAGE_OFFSET: usize = offset_of!(ArrayObject, storage);
pub const ARRAY_SIZE: usize = size_of::<ArrayObject>();

const _: () = assert!(ARRAY_HEADER_OFFSET == 0);
const _: () = assert!(ARRAY_ELEM_TY_OFFSET == 8);
const _: () = assert!(ARRAY_LEN_OFFSET == 16);
const _: () = assert!(ARRAY_STORAGE_OFFSET == 24);
const _: () = assert!(ARRAY_SIZE == 32);
const _: () = assert!(align_of::<ArrayObject>() == 16);

pub const ARRAY_STORAGE_HEADER_OFFSET: usize = offset_of!(ArrayStorageObject, header);
pub const ARRAY_STORAGE_CAP_OFFSET: usize = offset_of!(ArrayStorageObject, cap);
pub const ARRAY_STORAGE_DATA_OFFSET: usize = offset_of!(ArrayStorageObject, data);
pub const ARRAY_STORAGE_BASE_SIZE: usize = size_of::<ArrayStorageObject>();

const _: () = assert!(ARRAY_STORAGE_HEADER_OFFSET == 0);
const _: () = assert!(ARRAY_STORAGE_CAP_OFFSET == 8);
const _: () = assert!(ARRAY_STORAGE_DATA_OFFSET == 16);
const _: () = assert!(ARRAY_STORAGE_BASE_SIZE == 16);
const _: () = assert!(align_of::<ArrayStorageObject>() == 16);

// ============================================================================
// MapObject, MapEntriesObject, MapEntry, MapIndexObject
// ============================================================================

pub const MAP_ENTRY_KEY_OFFSET: usize = offset_of!(MapEntry, key);
pub const MAP_ENTRY_VAL_OFFSET: usize = offset_of!(MapEntry, val);
pub const MAP_ENTRY_OCCUPIED_OFFSET: usize = offset_of!(MapEntry, occupied);
pub const MAP_ENTRY_HASH_OFFSET: usize = offset_of!(MapEntry, hash);
pub const MAP_ENTRY_SIZE: usize = size_of::<MapEntry>();

const _: () = assert!(MAP_ENTRY_KEY_OFFSET == 0);
const _: () = assert!(MAP_ENTRY_VAL_OFFSET == 16);
const _: () = assert!(MAP_ENTRY_OCCUPIED_OFFSET == 32);
const _: () = assert!(MAP_ENTRY_HASH_OFFSET == 40);
const _: () = assert!(MAP_ENTRY_SIZE == 48);
const _: () = assert!(align_of::<MapEntry>() == 16);

pub const MAP_HEADER_OFFSET: usize = offset_of!(MapObject, header);
pub const MAP_LEN_OFFSET: usize = offset_of!(MapObject, len);
pub const MAP_USED_OFFSET: usize = offset_of!(MapObject, used);
pub const MAP_CAP_OFFSET: usize = offset_of!(MapObject, cap);
pub const MAP_KEY_TY_OFFSET: usize = offset_of!(MapObject, key_ty);
pub const MAP_VAL_TY_OFFSET: usize = offset_of!(MapObject, val_ty);
pub const MAP_ENTRIES_OFFSET: usize = offset_of!(MapObject, entries);
pub const MAP_INDEX_OFFSET: usize = offset_of!(MapObject, index);
pub const MAP_SIZE: usize = size_of::<MapObject>();

const _: () = assert!(MAP_HEADER_OFFSET == 0);
const _: () = assert!(MAP_LEN_OFFSET == 8);
const _: () = assert!(MAP_USED_OFFSET == 16);
const _: () = assert!(MAP_CAP_OFFSET == 24);
const _: () = assert!(MAP_KEY_TY_OFFSET == 32);
const _: () = assert!(MAP_VAL_TY_OFFSET == 40);
const _: () = assert!(MAP_ENTRIES_OFFSET == 48);
const _: () = assert!(MAP_INDEX_OFFSET == 56);
const _: () = assert!(MAP_SIZE == 64);
const _: () = assert!(align_of::<MapObject>() == 16);

pub const MAP_ENTRIES_HEADER_OFFSET: usize = offset_of!(MapEntriesObject, header);
pub const MAP_ENTRIES_CAP_OFFSET: usize = offset_of!(MapEntriesObject, cap);
pub const MAP_ENTRIES_DATA_OFFSET: usize = offset_of!(MapEntriesObject, entries);
pub const MAP_ENTRIES_BASE_SIZE: usize = size_of::<MapEntriesObject>();

const _: () = assert!(MAP_ENTRIES_HEADER_OFFSET == 0);
const _: () = assert!(MAP_ENTRIES_CAP_OFFSET == 8);
const _: () = assert!(MAP_ENTRIES_DATA_OFFSET == 16);
const _: () = assert!(MAP_ENTRIES_BASE_SIZE == 16);
const _: () = assert!(align_of::<MapEntriesObject>() == 16);

pub const MAP_INDEX_HEADER_OFFSET: usize = offset_of!(MapIndexObject, header);
pub const MAP_INDEX_BUCKET_COUNT_OFFSET: usize = offset_of!(MapIndexObject, bucket_count);
pub const MAP_INDEX_BUCKETS_OFFSET: usize = offset_of!(MapIndexObject, buckets);
pub const MAP_INDEX_BASE_SIZE: usize = size_of::<MapIndexObject>();

const _: () = assert!(MAP_INDEX_HEADER_OFFSET == 0);
const _: () = assert!(MAP_INDEX_BUCKET_COUNT_OFFSET == 8);
const _: () = assert!(MAP_INDEX_BUCKETS_OFFSET == 16);
const _: () = assert!(MAP_INDEX_BASE_SIZE == 16);
const _: () = assert!(align_of::<MapIndexObject>() == 16);

// ============================================================================
// BytesObject (non-moving Arc<[u8]> backing)
// ============================================================================

pub const BYTES_HEADER_OFFSET: usize = offset_of!(BytesObject, header);
pub const BYTES_LEN_OFFSET: usize = offset_of!(BytesObject, len);
pub const BYTES_DATA_PTR_OFFSET: usize = offset_of!(BytesObject, data_ptr);
pub const BYTES_BACKING_OFFSET: usize = offset_of!(BytesObject, backing);
pub const BYTES_SIZE: usize = size_of::<BytesObject>();

const _: () = assert!(BYTES_HEADER_OFFSET == 0);
const _: () = assert!(BYTES_LEN_OFFSET == 8);
const _: () = assert!(BYTES_DATA_PTR_OFFSET == 16);
const _: () = assert!(BYTES_BACKING_OFFSET == 24);
const _: () = assert!(BYTES_SIZE == 32);
const _: () = assert!(align_of::<BytesObject>() == 16);

// ============================================================================
// CellObject, TupleObject, ClosureObject, BoundMethodObject, RawFunctionObject
// ============================================================================

pub const CELL_HEADER_OFFSET: usize = offset_of!(CellObject, header);
pub const CELL_VALUE_OFFSET: usize = offset_of!(CellObject, value);
pub const CELL_SIZE: usize = size_of::<CellObject>();

const _: () = assert!(CELL_HEADER_OFFSET == 0);
const _: () = assert!(CELL_VALUE_OFFSET == 16);
const _: () = assert!(CELL_SIZE == 32);
const _: () = assert!(align_of::<CellObject>() == 16);

pub const TUPLE_HEADER_OFFSET: usize = offset_of!(TupleObject, header);
pub const TUPLE_LEN_OFFSET: usize = offset_of!(TupleObject, len);
pub const TUPLE_SLOTS_OFFSET: usize = offset_of!(TupleObject, slots);
pub const TUPLE_BASE_SIZE: usize = size_of::<TupleObject>();

const _: () = assert!(TUPLE_HEADER_OFFSET == 0);
const _: () = assert!(TUPLE_LEN_OFFSET == 8);
const _: () = assert!(TUPLE_SLOTS_OFFSET == 16);
const _: () = assert!(TUPLE_BASE_SIZE == 16);
const _: () = assert!(align_of::<TupleObject>() == 16);

pub const CLOSURE_HEADER_OFFSET: usize = offset_of!(ClosureObject, header);
pub const CLOSURE_FN_PTR_OFFSET: usize = offset_of!(ClosureObject, fn_ptr);
pub const CLOSURE_FRAME_PTR_OFFSET: usize = offset_of!(ClosureObject, frame_ptr);
pub const CLOSURE_CAPTURE_COUNT_OFFSET: usize = offset_of!(ClosureObject, capture_count);
pub const CLOSURE_CAPTURES_OFFSET: usize = offset_of!(ClosureObject, captures);
pub const CLOSURE_BASE_SIZE: usize = size_of::<ClosureObject>();

const _: () = assert!(CLOSURE_HEADER_OFFSET == 0);
const _: () = assert!(CLOSURE_FN_PTR_OFFSET == 8);
const _: () = assert!(CLOSURE_FRAME_PTR_OFFSET == 16);
const _: () = assert!(CLOSURE_CAPTURE_COUNT_OFFSET == 24);
const _: () = assert!(CLOSURE_CAPTURES_OFFSET == 32);
const _: () = assert!(CLOSURE_BASE_SIZE == 32);
const _: () = assert!(align_of::<ClosureObject>() == 16);

pub const BOUND_METHOD_HEADER_OFFSET: usize = offset_of!(BoundMethodObject, header);
pub const BOUND_METHOD_FN_PTR_OFFSET: usize = offset_of!(BoundMethodObject, fn_ptr);
pub const BOUND_METHOD_RECEIVER_OFFSET: usize = offset_of!(BoundMethodObject, receiver);
pub const BOUND_METHOD_SIZE: usize = size_of::<BoundMethodObject>();

const _: () = assert!(BOUND_METHOD_HEADER_OFFSET == 0);
const _: () = assert!(BOUND_METHOD_FN_PTR_OFFSET == 8);
const _: () = assert!(BOUND_METHOD_RECEIVER_OFFSET == 16);
const _: () = assert!(BOUND_METHOD_SIZE == 32);
const _: () = assert!(align_of::<BoundMethodObject>() == 16);

pub const RAW_FUNCTION_HEADER_OFFSET: usize = offset_of!(RawFunctionObject, header);
pub const RAW_FUNCTION_FN_PTR_OFFSET: usize = offset_of!(RawFunctionObject, fn_ptr);
pub const RAW_FUNCTION_NAME_PTR_OFFSET: usize = offset_of!(RawFunctionObject, name_ptr);
pub const RAW_FUNCTION_NAME_LEN_OFFSET: usize = offset_of!(RawFunctionObject, name_len);
pub const RAW_FUNCTION_SIZE: usize = size_of::<RawFunctionObject>();

const _: () = assert!(RAW_FUNCTION_HEADER_OFFSET == 0);
const _: () = assert!(RAW_FUNCTION_FN_PTR_OFFSET == 8);
const _: () = assert!(RAW_FUNCTION_NAME_PTR_OFFSET == 16);
const _: () = assert!(RAW_FUNCTION_NAME_LEN_OFFSET == 24);
const _: () = assert!(RAW_FUNCTION_SIZE == 32);
const _: () = assert!(align_of::<RawFunctionObject>() == 16);

pub const REALIZED_FUNCTION_HEADER_OFFSET: usize = offset_of!(RealizedFunctionObject, header);
pub const REALIZED_FUNCTION_FN_PTR_OFFSET: usize = offset_of!(RealizedFunctionObject, fn_ptr);
pub const REALIZED_FUNCTION_RAW_FN_OFFSET: usize = offset_of!(RealizedFunctionObject, raw_fn);
pub const REALIZED_FUNCTION_TYPE_ARG_COUNT_OFFSET: usize =
    offset_of!(RealizedFunctionObject, type_arg_count);
pub const REALIZED_FUNCTION_TYPE_ARGS_OFFSET: usize = offset_of!(RealizedFunctionObject, type_args);
pub const REALIZED_FUNCTION_BASE_SIZE: usize = size_of::<RealizedFunctionObject>();

const _: () = assert!(REALIZED_FUNCTION_HEADER_OFFSET == 0);
const _: () = assert!(REALIZED_FUNCTION_FN_PTR_OFFSET == 8);
const _: () = assert!(REALIZED_FUNCTION_RAW_FN_OFFSET == 16);
const _: () = assert!(REALIZED_FUNCTION_TYPE_ARG_COUNT_OFFSET == 24);
const _: () = assert!(REALIZED_FUNCTION_TYPE_ARGS_OFFSET == 32);
const _: () = assert!(REALIZED_FUNCTION_BASE_SIZE == 32);
const _: () = assert!(align_of::<RealizedFunctionObject>() == 16);

pub const HOST_CLOSURE_HEADER_OFFSET: usize = offset_of!(HostClosureObject, header);
pub const HOST_CLOSURE_FN_PTR_OFFSET: usize = offset_of!(HostClosureObject, fn_ptr);
pub const HOST_CLOSURE_DROP_FN_OFFSET: usize = offset_of!(HostClosureObject, drop_fn);
pub const HOST_CLOSURE_DATA_OFFSET: usize = offset_of!(HostClosureObject, data);
pub const HOST_CLOSURE_SIZE: usize = size_of::<HostClosureObject>();

const _: () = assert!(HOST_CLOSURE_HEADER_OFFSET == 0);
const _: () = assert!(HOST_CLOSURE_FN_PTR_OFFSET == 8);
const _: () = assert!(HOST_CLOSURE_DROP_FN_OFFSET == 16);
const _: () = assert!(HOST_CLOSURE_DATA_OFFSET == 24);
const _: () = assert!(HOST_CLOSURE_SIZE == 32);
const _: () = assert!(align_of::<HostClosureObject>() == 16);

pub const RUST_INSTANCE_HEADER_OFFSET: usize = offset_of!(RustInstanceObject, header);
pub const RUST_INSTANCE_CLASS_OFFSET: usize = offset_of!(RustInstanceObject, class);
pub const RUST_INSTANCE_DATA_OFFSET: usize = offset_of!(RustInstanceObject, data);
pub const RUST_INSTANCE_DROP_FN_OFFSET: usize = offset_of!(RustInstanceObject, drop_fn);
pub const RUST_INSTANCE_GENERIC_COUNT_OFFSET: usize = offset_of!(RustInstanceObject, generic_count);
pub const RUST_INSTANCE_GENERICS_OFFSET: usize = offset_of!(RustInstanceObject, generics);
pub const RUST_INSTANCE_BASE_SIZE: usize = size_of::<RustInstanceObject>();

const _: () = assert!(RUST_INSTANCE_HEADER_OFFSET == 0);
const _: () = assert!(RUST_INSTANCE_CLASS_OFFSET == 8);
const _: () = assert!(RUST_INSTANCE_DATA_OFFSET == 16);
const _: () = assert!(RUST_INSTANCE_DROP_FN_OFFSET == 24);
const _: () = assert!(RUST_INSTANCE_GENERIC_COUNT_OFFSET == 32);
const _: () = assert!(RUST_INSTANCE_GENERICS_OFFSET == 48);
const _: () = assert!(RUST_INSTANCE_BASE_SIZE == 48);
const _: () = assert!(align_of::<RustInstanceObject>() == 16);

pub const ENUM_HEADER_OFFSET: usize = offset_of!(EnumObject, header);
pub const ENUM_NAME_PTR_OFFSET: usize = offset_of!(EnumObject, name_ptr);
pub const ENUM_NAME_LEN_OFFSET: usize = offset_of!(EnumObject, name_len);
pub const ENUM_PACKAGE_PTR_OFFSET: usize = offset_of!(EnumObject, package_ptr);
pub const ENUM_PACKAGE_LEN_OFFSET: usize = offset_of!(EnumObject, package_len);
pub const ENUM_VARIANTS_PTR_OFFSET: usize = offset_of!(EnumObject, variants_ptr);
pub const ENUM_VARIANT_COUNT_OFFSET: usize = offset_of!(EnumObject, variant_count);
pub const ENUM_SIZE: usize = size_of::<EnumObject>();

const _: () = assert!(ENUM_HEADER_OFFSET == 0);
const _: () = assert!(ENUM_NAME_PTR_OFFSET == 8);
const _: () = assert!(ENUM_NAME_LEN_OFFSET == 16);
const _: () = assert!(ENUM_PACKAGE_PTR_OFFSET == 24);
const _: () = assert!(ENUM_PACKAGE_LEN_OFFSET == 32);
const _: () = assert!(ENUM_VARIANTS_PTR_OFFSET == 40);
const _: () = assert!(ENUM_VARIANT_COUNT_OFFSET == 48);
const _: () = assert!(ENUM_SIZE == 64);
const _: () = assert!(align_of::<EnumObject>() == 16);

// ============================================================================
// InterfaceObject, ImplRuleDesc, TypeObject, FutureObject, Bigint/Owned/Plain/Package
// ============================================================================

pub const IMPL_RULE_FOR_CLASS_OFFSET: usize = offset_of!(ImplRuleDesc, for_class);
pub const IMPL_RULE_FOR_TY_OFFSET: usize = offset_of!(ImplRuleDesc, for_ty);
pub const IMPL_RULE_METHODS_PTR_OFFSET: usize = offset_of!(ImplRuleDesc, methods_ptr);
pub const IMPL_RULE_METHOD_COUNT_OFFSET: usize = offset_of!(ImplRuleDesc, method_count);
pub const IMPL_RULE_FIELD_OFFSETS_PTR_OFFSET: usize = offset_of!(ImplRuleDesc, field_offsets_ptr);
pub const IMPL_RULE_FIELD_COUNT_OFFSET: usize = offset_of!(ImplRuleDesc, field_count);
pub const IMPL_RULE_SIZE: usize = size_of::<ImplRuleDesc>();

const _: () = assert!(IMPL_RULE_FOR_CLASS_OFFSET == 0);
const _: () = assert!(IMPL_RULE_FOR_TY_OFFSET == 8);
const _: () = assert!(IMPL_RULE_METHODS_PTR_OFFSET == 16);
const _: () = assert!(IMPL_RULE_METHOD_COUNT_OFFSET == 24);
const _: () = assert!(IMPL_RULE_FIELD_OFFSETS_PTR_OFFSET == 32);
const _: () = assert!(IMPL_RULE_FIELD_COUNT_OFFSET == 40);
const _: () = assert!(IMPL_RULE_SIZE == 48);

pub const INTERFACE_HEADER_OFFSET: usize = offset_of!(InterfaceObject, header);
pub const INTERFACE_NAME_PTR_OFFSET: usize = offset_of!(InterfaceObject, name_ptr);
pub const INTERFACE_NAME_LEN_OFFSET: usize = offset_of!(InterfaceObject, name_len);
pub const INTERFACE_METHOD_COUNT_OFFSET: usize = offset_of!(InterfaceObject, method_count);
pub const INTERFACE_FIELD_COUNT_OFFSET: usize = offset_of!(InterfaceObject, field_count);
pub const INTERFACE_DEFAULT_METHODS_PTR_OFFSET: usize =
    offset_of!(InterfaceObject, default_methods_ptr);
pub const INTERFACE_RULES_PTR_OFFSET: usize = offset_of!(InterfaceObject, rules_ptr);
pub const INTERFACE_RULE_COUNT_OFFSET: usize = offset_of!(InterfaceObject, rule_count);
pub const INTERFACE_SIZE: usize = size_of::<InterfaceObject>();

const _: () = assert!(INTERFACE_HEADER_OFFSET == 0);
const _: () = assert!(INTERFACE_NAME_PTR_OFFSET == 8);
const _: () = assert!(INTERFACE_NAME_LEN_OFFSET == 16);
const _: () = assert!(INTERFACE_METHOD_COUNT_OFFSET == 24);
const _: () = assert!(INTERFACE_FIELD_COUNT_OFFSET == 28);
const _: () = assert!(INTERFACE_DEFAULT_METHODS_PTR_OFFSET == 32);
const _: () = assert!(INTERFACE_RULES_PTR_OFFSET == 40);
const _: () = assert!(INTERFACE_RULE_COUNT_OFFSET == 48);
const _: () = assert!(INTERFACE_SIZE == 64);
const _: () = assert!(align_of::<InterfaceObject>() == 16);

pub const TYPE_HEADER_OFFSET: usize = offset_of!(TypeObject, header);
pub const TYPE_KIND_OFFSET: usize = offset_of!(TypeObject, kind);
pub const TYPE_FLAGS_OFFSET: usize = offset_of!(TypeObject, flags);
pub const TYPE_CLASS_OFFSET: usize = offset_of!(TypeObject, class);
pub const TYPE_INTERFACE_OFFSET: usize = offset_of!(TypeObject, interface);
pub const TYPE_ARGS_PTR_OFFSET: usize = offset_of!(TypeObject, args_ptr);
pub const TYPE_ARGS_LEN_OFFSET: usize = offset_of!(TypeObject, args_len);
pub const TYPE_LITERAL_TAG_OFFSET: usize = offset_of!(TypeObject, literal_tag);
pub const TYPE_LITERAL_PAYLOAD_OFFSET: usize = offset_of!(TypeObject, literal_payload);
pub const TYPE_SIZE: usize = size_of::<TypeObject>();

const _: () = assert!(TYPE_HEADER_OFFSET == 0);
const _: () = assert!(TYPE_KIND_OFFSET == 8);
const _: () = assert!(TYPE_CLASS_OFFSET == 16);
const _: () = assert!(TYPE_INTERFACE_OFFSET == 24);
const _: () = assert!(TYPE_ARGS_PTR_OFFSET == 32);
const _: () = assert!(TYPE_ARGS_LEN_OFFSET == 40);
const _: () = assert!(TYPE_LITERAL_TAG_OFFSET == 48);
const _: () = assert!(TYPE_LITERAL_PAYLOAD_OFFSET == 56);
const _: () = assert!(TYPE_SIZE == 64);
const _: () = assert!(align_of::<TypeObject>() == 16);

pub const FUTURE_HEADER_OFFSET: usize = offset_of!(FutureObject, header);
pub const FUTURE_STATE_OFFSET: usize = offset_of!(FutureObject, state);
pub const FUTURE_VALUE_OFFSET: usize = offset_of!(FutureObject, value);
pub const FUTURE_CONTEXT_OFFSET: usize = offset_of!(FutureObject, context);
pub const FUTURE_WAITERS_OFFSET: usize = offset_of!(FutureObject, waiters);
pub const FUTURE_TASK_PTR_OFFSET: usize = offset_of!(FutureObject, task_ptr);
pub const FUTURE_SIZE: usize = size_of::<FutureObject>();

const _: () = assert!(FUTURE_HEADER_OFFSET == 0);
const _: () = assert!(FUTURE_STATE_OFFSET == 8);
const _: () = assert!(FUTURE_VALUE_OFFSET == 16);
const _: () = assert!(FUTURE_CONTEXT_OFFSET == 32);
const _: () = assert!(FUTURE_WAITERS_OFFSET == 48);
const _: () = assert!(FUTURE_TASK_PTR_OFFSET == 56);
const _: () = assert!(FUTURE_SIZE == 64);
const _: () = assert!(align_of::<FutureObject>() == 16);

pub const BIGINT_HEADER_OFFSET: usize = offset_of!(BigintObject, header);
pub const BIGINT_LIMB_COUNT_OFFSET: usize = offset_of!(BigintObject, limb_count);
pub const BIGINT_LIMBS_OFFSET: usize = offset_of!(BigintObject, limbs);
pub const BIGINT_BASE_SIZE: usize = size_of::<BigintObject>();

const _: () = assert!(BIGINT_HEADER_OFFSET == 0);
const _: () = assert!(BIGINT_LIMB_COUNT_OFFSET == 8);
const _: () = assert!(BIGINT_LIMBS_OFFSET == 16);
const _: () = assert!(BIGINT_BASE_SIZE == 16);
const _: () = assert!(align_of::<BigintObject>() == 16);

pub const OWNED_HEADER_OFFSET: usize = offset_of!(OwnedObject, header);
pub const OWNED_DROP_FN_OFFSET: usize = offset_of!(OwnedObject, drop_fn);
pub const OWNED_DATA_OFFSET: usize = offset_of!(OwnedObject, data);
pub const OWNED_SIZE: usize = size_of::<OwnedObject>();

const _: () = assert!(OWNED_HEADER_OFFSET == 0);
const _: () = assert!(OWNED_DROP_FN_OFFSET == 8);
const _: () = assert!(OWNED_DATA_OFFSET == 16);
const _: () = assert!(OWNED_SIZE == 32);
const _: () = assert!(align_of::<OwnedObject>() == 16);

pub const PLAIN_HEADER_OFFSET: usize = offset_of!(PlainObject, header);
pub const PLAIN_WORDS_OFFSET: usize = offset_of!(PlainObject, words);
pub const PLAIN_DATA_OFFSET: usize = offset_of!(PlainObject, data);
pub const PLAIN_BASE_SIZE: usize = size_of::<PlainObject>();

const _: () = assert!(PLAIN_HEADER_OFFSET == 0);
const _: () = assert!(PLAIN_WORDS_OFFSET == 8);
const _: () = assert!(PLAIN_DATA_OFFSET == 16);
const _: () = assert!(PLAIN_BASE_SIZE == 16);
const _: () = assert!(align_of::<PlainObject>() == 16);

pub const PACKAGE_HEADER_OFFSET: usize = offset_of!(PackageObject, header);
pub const PACKAGE_NAME_PTR_OFFSET: usize = offset_of!(PackageObject, name_ptr);
pub const PACKAGE_NAME_LEN_OFFSET: usize = offset_of!(PackageObject, name_len);
pub const PACKAGE_SIZE: usize = size_of::<PackageObject>();

const _: () = assert!(PACKAGE_HEADER_OFFSET == 0);
const _: () = assert!(PACKAGE_NAME_PTR_OFFSET == 8);
const _: () = assert!(PACKAGE_NAME_LEN_OFFSET == 16);
const _: () = assert!(PACKAGE_SIZE == 32);
const _: () = assert!(align_of::<PackageObject>() == 16);

// ============================================================================
// AnchorSegment & OSWorkerHeader (pinned register ABI)
// ============================================================================

pub const ANCHOR_SEGMENT_PREV_OFFSET: usize = offset_of!(AnchorSegment, prev);
pub const ANCHOR_SEGMENT_STOP_FP_OFFSET: usize = offset_of!(AnchorSegment, stop_fp);
pub const ANCHOR_SEGMENT_SP_OFFSET: usize = offset_of!(AnchorSegment, anchor_sp);
pub const ANCHOR_SEGMENT_PC_OFFSET: usize = offset_of!(AnchorSegment, anchor_pc);
pub const ANCHOR_SEGMENT_FP_OFFSET: usize = offset_of!(AnchorSegment, anchor_fp);
pub const ANCHOR_SEGMENT_SIZE: usize = size_of::<AnchorSegment>();

const _: () = assert!(ANCHOR_SEGMENT_PREV_OFFSET == 0);
const _: () = assert!(ANCHOR_SEGMENT_STOP_FP_OFFSET == 8);
const _: () = assert!(ANCHOR_SEGMENT_SP_OFFSET == 16);
const _: () = assert!(ANCHOR_SEGMENT_PC_OFFSET == 24);
const _: () = assert!(ANCHOR_SEGMENT_FP_OFFSET == 32);
const _: () = assert!(ANCHOR_SEGMENT_SIZE == 40);
const _: () = assert!(align_of::<AnchorSegment>() == 8);

pub const OS_WORKER_ALLOCATION_CURSOR_OFFSET: usize = offset_of!(OSWorkerHeader, allocation_cursor);
pub const OS_WORKER_ALLOCATION_LIMIT_OFFSET: usize = offset_of!(OSWorkerHeader, allocation_limit);
pub const OS_WORKER_STACK_LIMIT_OFFSET: usize = offset_of!(OSWorkerHeader, stack_limit);
pub const OS_WORKER_ANCHOR_HEAD_OFFSET: usize = offset_of!(OSWorkerHeader, anchor_head);
pub const OS_WORKER_GLOBALS_PTR_OFFSET: usize = offset_of!(OSWorkerHeader, globals_ptr);
pub const OS_WORKER_GLOBALS_LEN_OFFSET: usize = offset_of!(OSWorkerHeader, globals_len);
pub const OS_WORKER_THROWN_VALUE_OFFSET: usize = offset_of!(OSWorkerHeader, thrown_value);
pub const OS_WORKER_THROWN_CONTEXT_OFFSET: usize = offset_of!(OSWorkerHeader, thrown_context);
pub const OS_WORKER_HAS_EXCEPTION_OFFSET: usize = offset_of!(OSWorkerHeader, has_exception);
pub const OS_WORKER_ID_OFFSET: usize = offset_of!(OSWorkerHeader, worker_id);
pub const OS_WORKER_RUST_DEPTH_OFFSET: usize = offset_of!(OSWorkerHeader, rust_depth);
pub const OS_WORKER_CURRENT_TASK_OFFSET: usize = offset_of!(OSWorkerHeader, current_task);
pub const OS_WORKER_SCHEDULER_SP_OFFSET: usize = offset_of!(OSWorkerHeader, scheduler_sp);
pub const OS_WORKER_RUNTIME_OFFSET: usize = offset_of!(OSWorkerHeader, runtime);
pub const OS_WORKER_ALLOCATION_BUFFER_SIZE_OFFSET: usize =
    offset_of!(OSWorkerHeader, allocation_buffer_size);
pub const OS_WORKER_SAFEPOINT_STATE_OFFSET: usize = offset_of!(OSWorkerHeader, safepoint_state);
pub const OS_WORKER_PARK_FLAGS_OFFSET: usize = offset_of!(OSWorkerHeader, park_flags);
pub const OS_WORKER_TELEMETRY_STATE_OFFSET: usize = offset_of!(OSWorkerHeader, telemetry_state);
pub const OS_WORKER_SCHEDULER_TEB_SAVE_OFFSET: usize =
    offset_of!(OSWorkerHeader, scheduler_teb_save);
pub const OS_WORKER_HEADER_SIZE: usize = size_of::<OSWorkerHeader>();

const _: () = assert!(OS_WORKER_ALLOCATION_CURSOR_OFFSET == 0);
const _: () = assert!(OS_WORKER_ALLOCATION_LIMIT_OFFSET == 8);
const _: () = assert!(OS_WORKER_STACK_LIMIT_OFFSET == 16);
const _: () = assert!(OS_WORKER_ANCHOR_HEAD_OFFSET == 24);
const _: () = assert!(OS_WORKER_GLOBALS_PTR_OFFSET == 32);
const _: () = assert!(OS_WORKER_GLOBALS_LEN_OFFSET == 40);
const _: () = assert!(OS_WORKER_THROWN_VALUE_OFFSET == 48);
const _: () = assert!(OS_WORKER_THROWN_CONTEXT_OFFSET == 64);
const _: () = assert!(OS_WORKER_HAS_EXCEPTION_OFFSET == 80);
const _: () = assert!(OS_WORKER_ID_OFFSET == 88);
const _: () = assert!(OS_WORKER_RUST_DEPTH_OFFSET == 92);
const _: () = assert!(OS_WORKER_CURRENT_TASK_OFFSET == 96);
const _: () = assert!(OS_WORKER_SCHEDULER_SP_OFFSET == 104);
const _: () = assert!(OS_WORKER_RUNTIME_OFFSET == 112);
const _: () = assert!(OS_WORKER_ALLOCATION_BUFFER_SIZE_OFFSET == 120);
const _: () = assert!(OS_WORKER_SAFEPOINT_STATE_OFFSET == 128);
const _: () = assert!(OS_WORKER_PARK_FLAGS_OFFSET == 132);
const _: () = assert!(OS_WORKER_TELEMETRY_STATE_OFFSET == 136);
const _: () = assert!(OS_WORKER_SCHEDULER_TEB_SAVE_OFFSET == 144);
const _: () = assert!(offset_of!(OSWorkerHeader, _pad) == 152);
const _: () = assert!(OS_WORKER_HEADER_SIZE == 160);
const _: () = assert!(align_of::<OSWorkerHeader>() == 16);
