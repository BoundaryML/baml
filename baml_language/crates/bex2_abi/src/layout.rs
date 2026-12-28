//! Compile-time pinned byte sizes, alignments, and field offsets for codegen
//! and assembly consumers, derived directly from `bex2_heap_types`, `bex2_heap`,
//! and [`crate::OSWorker`].

use core::mem::{align_of, offset_of, size_of};

pub use bex2_heap::{
    ARRAY_STORAGE_DATA_OFFSET, BIGINT_LIMBS_OFFSET, BOUND_METHOD_TYPE_ARGS_OFFSET,
    CLASS_FIELDS_OFFSET, CLOSURE_CAPTURES_OFFSET, ENUM_VARIANTS_OFFSET, HOST_CLOSURE_PARAMS_OFFSET,
    IMPL_RULE_TABLE_RULES_OFFSET, INSTANCE_SLOTS_OFFSET, INTERFACE_METHODS_OFFSET,
    MAP_ENTRIES_RECORDS_OFFSET, MAP_INDEX_SLOTS_OFFSET, REALIZED_FUNCTION_TYPE_ARGS_OFFSET,
    RUST_INSTANCE_SLOTS_OFFSET, SAFEPOINT_AT_SAFEPOINT, SAFEPOINT_IDLE, SAFEPOINT_IN_NATIVE,
    SAFEPOINT_RUNNING, SAFEPOINT_STW_HOLD, TUPLE_DATA_OFFSET, VALUE_ALIGN, WORD_SIZE, align_up_16,
    checked_align_up_16,
};
use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, BigIntObject, BoundMethodObject, BytesObject, CellObject,
    ClassObject, ClosureCapture, ClosureObject, EnumVariantObject, FutureObject, HostClosureObject,
    InstanceObject, MapEntriesObject, MapIndexObject, MapObject, MapRecord, ObjectHeader,
    RawFunctionObject, RealizedFunctionObject, RustInstanceObject, SmallStringObject, StringObject,
    StringSliceObject, TombstoneObject, TupleObject, TupleSlot, Value,
};

/// Byte size of a uniform [`Value`] slot.
pub const VALUE_SIZE: usize = 16;

// ============================================================================
// Value Offsets
// ============================================================================

pub const VALUE_HEADER_OFFSET: usize = 0;
pub const VALUE_PAYLOAD_OFFSET: usize = 8;

const _: () = assert!(size_of::<Value>() == VALUE_SIZE);
const _: () = assert!(align_of::<Value>() == VALUE_ALIGN);

// ============================================================================
// Object Header & Tombstone
// ============================================================================

pub const OBJECT_HEADER_LAYOUT_OFFSET: usize = offset_of!(ObjectHeader, layout);
pub const OBJECT_HEADER_FLAGS_OFFSET: usize = offset_of!(ObjectHeader, flags);
pub const OBJECT_HEADER_SIZE: usize = size_of::<ObjectHeader>();

const _: () = assert!(OBJECT_HEADER_LAYOUT_OFFSET == 0);
const _: () = assert!(OBJECT_HEADER_FLAGS_OFFSET == 1);
const _: () = assert!(OBJECT_HEADER_SIZE == 2);

pub const TOMBSTONE_FORWARD_OFFSET: usize = offset_of!(TombstoneObject, forward);
pub const TOMBSTONE_SIZE: usize = size_of::<TombstoneObject>();

const _: () = assert!(TOMBSTONE_FORWARD_OFFSET == 8);
const _: () = assert!(TOMBSTONE_SIZE == 16);

// ============================================================================
// InstanceObject & RustInstanceObject
// ============================================================================

pub const INSTANCE_TYPE_ARGS_OFFSET: usize = offset_of!(InstanceObject, type_args);
pub const INSTANCE_FIELDS_OFFSET: usize = offset_of!(InstanceObject, fields);
pub const INSTANCE_TYPE_TAG_OFFSET: usize = offset_of!(InstanceObject, type_tag);
pub const INSTANCE_CLASS_OFFSET: usize = offset_of!(InstanceObject, class);
pub const INSTANCE_IDENTITY_ID_OFFSET: usize = offset_of!(InstanceObject, identity_id);

const _: () = assert!(INSTANCE_TYPE_ARGS_OFFSET == 2);
const _: () = assert!(INSTANCE_FIELDS_OFFSET == 4);
const _: () = assert!(INSTANCE_TYPE_TAG_OFFSET == 8);
const _: () = assert!(INSTANCE_CLASS_OFFSET == 16);
const _: () = assert!(INSTANCE_IDENTITY_ID_OFFSET == 24);
const _: () = assert!(INSTANCE_SLOTS_OFFSET == 32);

pub const RUST_INSTANCE_TYPE_ARGS_OFFSET: usize = offset_of!(RustInstanceObject, type_args);
pub const RUST_INSTANCE_TYPE_TAG_OFFSET: usize = offset_of!(RustInstanceObject, type_tag);
pub const RUST_INSTANCE_CLASS_OFFSET: usize = offset_of!(RustInstanceObject, class);
pub const RUST_INSTANCE_PAYLOAD_OFFSET: usize = offset_of!(RustInstanceObject, payload);
pub const RUST_INSTANCE_IDENTITY_ID_OFFSET: usize = offset_of!(RustInstanceObject, identity_id);

const _: () = assert!(RUST_INSTANCE_TYPE_ARGS_OFFSET == 2);
const _: () = assert!(RUST_INSTANCE_TYPE_TAG_OFFSET == 8);
const _: () = assert!(RUST_INSTANCE_CLASS_OFFSET == 16);
const _: () = assert!(RUST_INSTANCE_PAYLOAD_OFFSET == 24);
const _: () = assert!(RUST_INSTANCE_IDENTITY_ID_OFFSET == 40);
const _: () = assert!(RUST_INSTANCE_SLOTS_OFFSET == 48);

// ============================================================================
// ClassObject & EnumVariantObject
// ============================================================================

pub const CLASS_FIELD_COUNT_OFFSET: usize = offset_of!(ClassObject, field_count);
pub const CLASS_TYPE_ARGS_OFFSET: usize = offset_of!(ClassObject, type_args);
pub const CLASS_KIND_OFFSET: usize = offset_of!(ClassObject, kind);
pub const CLASS_TYPE_TAG_OFFSET: usize = offset_of!(ClassObject, type_tag);
pub const CLASS_NAME_OFFSET: usize = offset_of!(ClassObject, name);
pub const CLASS_METHODS_OFFSET: usize = offset_of!(ClassObject, methods);
pub const CLASS_CLEANUP_OFFSET: usize = offset_of!(ClassObject, cleanup);

const _: () = assert!(CLASS_FIELD_COUNT_OFFSET == 2);
const _: () = assert!(CLASS_TYPE_ARGS_OFFSET == 4);
const _: () = assert!(CLASS_KIND_OFFSET == 6);
const _: () = assert!(CLASS_TYPE_TAG_OFFSET == 8);
const _: () = assert!(CLASS_NAME_OFFSET == 16);

pub const ENUM_VARIANT_INDEX_OFFSET: usize = offset_of!(EnumVariantObject, index);
pub const ENUM_VARIANT_TYPE_TAG_OFFSET: usize = offset_of!(EnumVariantObject, type_tag);
pub const ENUM_VARIANT_OWNER_OFFSET: usize = offset_of!(EnumVariantObject, owner);
pub const ENUM_VARIANT_NAME_OFFSET: usize = offset_of!(EnumVariantObject, name);

const _: () = assert!(ENUM_VARIANT_INDEX_OFFSET == 4);
const _: () = assert!(ENUM_VARIANT_TYPE_TAG_OFFSET == 8);
const _: () = assert!(ENUM_VARIANT_OWNER_OFFSET == 16);
const _: () = assert!(ENUM_VARIANT_NAME_OFFSET == 24);

// ============================================================================
// String Layouts (SmallString, String, StringSlice)
// ============================================================================

pub const SMALL_STRING_HEADER_OFFSET: usize = 0;
pub const SMALL_STRING_LEN_OFFSET: usize = offset_of!(SmallStringObject, len);
pub const SMALL_STRING_TEXT_OFFSET: usize = offset_of!(SmallStringObject, text);
pub const SMALL_STRING_SIZE: usize = size_of::<SmallStringObject>();

const _: () = assert!(SMALL_STRING_LEN_OFFSET == 2);
const _: () = assert!(SMALL_STRING_TEXT_OFFSET == 3);
const _: () = assert!(SMALL_STRING_SIZE == 32);

pub const STRING_HASH_OFFSET: usize = offset_of!(StringObject, hash);
pub const STRING_BYTE_LEN_OFFSET: usize = offset_of!(StringObject, byte_len);
pub const STRING_CHAR_LEN_OFFSET: usize = offset_of!(StringObject, char_len);
pub const STRING_TEXT_OFFSET: usize = offset_of!(StringObject, text);
pub const STRING_SIZE: usize = size_of::<StringObject>();

const _: () = assert!(STRING_HASH_OFFSET == 4);
const _: () = assert!(STRING_BYTE_LEN_OFFSET == 8);
const _: () = assert!(STRING_CHAR_LEN_OFFSET == 16);
const _: () = assert!(STRING_TEXT_OFFSET == 24);
const _: () = assert!(STRING_SIZE == 32);

pub const STRING_SLICE_HASH_OFFSET: usize = offset_of!(StringSliceObject, hash);
pub const STRING_SLICE_BYTE_LEN_OFFSET: usize = offset_of!(StringSliceObject, byte_len);
pub const STRING_SLICE_CHAR_LEN_OFFSET: usize = offset_of!(StringSliceObject, char_len);
pub const STRING_SLICE_TEXT_OFFSET: usize = offset_of!(StringSliceObject, text);
pub const STRING_SLICE_OFFSET_OFFSET: usize = offset_of!(StringSliceObject, offset);
pub const STRING_SLICE_SIZE: usize = size_of::<StringSliceObject>();

const _: () = assert!(STRING_SLICE_HASH_OFFSET == 4);
const _: () = assert!(STRING_SLICE_BYTE_LEN_OFFSET == 8);
const _: () = assert!(STRING_SLICE_CHAR_LEN_OFFSET == 12);
const _: () = assert!(STRING_SLICE_TEXT_OFFSET == 16);
const _: () = assert!(STRING_SLICE_OFFSET_OFFSET == 24);
const _: () = assert!(STRING_SLICE_SIZE == 32);

/// The smallest string byte length whose off-heap backing escape analysis
/// releases early instead of waiting for GC.
pub const STRING_RELEASE_MIN_BYTES: usize = bex2_heap::LARGE_OBJECT_THRESHOLD;

// ============================================================================
// ArrayObject & ArrayStorageObject
// ============================================================================

pub const ARRAY_TY_OFFSET: usize = offset_of!(ArrayObject, ty);
pub const ARRAY_LEN_OFFSET: usize = offset_of!(ArrayObject, len);
pub const ARRAY_PTR_OFFSET: usize = offset_of!(ArrayObject, ptr);
pub const ARRAY_SIZE: usize = size_of::<ArrayObject>();

const _: () = assert!(ARRAY_TY_OFFSET == 8);
const _: () = assert!(ARRAY_LEN_OFFSET == 16);
const _: () = assert!(ARRAY_PTR_OFFSET == 24);
const _: () = assert!(ARRAY_SIZE == 32);

pub const ARRAY_STORAGE_CAPACITY_OFFSET: usize = offset_of!(ArrayStorageObject, capacity);

const _: () = assert!(ARRAY_STORAGE_CAPACITY_OFFSET == 8);

/// The smallest array capacity whose storage goes to the large-object space.
pub const ARRAY_STORAGE_LARGE_MIN_CAPACITY: usize = {
    let mut cap = 1;
    while bex2_heap::array_storage_alloc_size(cap) <= bex2_heap::LARGE_OBJECT_THRESHOLD {
        cap += 1;
    }
    cap
};
const _: () = assert!(ARRAY_STORAGE_DATA_OFFSET == 16);

// ============================================================================
// MapObject, MapEntriesObject, MapRecord, MapIndexObject
// ============================================================================

pub const MAP_KEY_TY_OFFSET: usize = offset_of!(MapObject, key_ty);
pub const MAP_VALUE_TY_OFFSET: usize = offset_of!(MapObject, value_ty);
pub const MAP_LEN_OFFSET: usize = offset_of!(MapObject, len);
pub const MAP_USED_OFFSET: usize = offset_of!(MapObject, used);
pub const MAP_ENTRIES_OFFSET: usize = offset_of!(MapObject, entries);
pub const MAP_INDEX_OFFSET: usize = offset_of!(MapObject, index);
pub const MAP_MASK_OFFSET: usize = offset_of!(MapObject, mask);
pub const MAP_EPOCH_OFFSET: usize = offset_of!(MapObject, epoch);
pub const MAP_SIZE: usize = size_of::<MapObject>();

const _: () = assert!(MAP_KEY_TY_OFFSET == 8);
const _: () = assert!(MAP_VALUE_TY_OFFSET == 16);
const _: () = assert!(MAP_LEN_OFFSET == 24);
const _: () = assert!(MAP_USED_OFFSET == 28);
const _: () = assert!(MAP_ENTRIES_OFFSET == 32);
const _: () = assert!(MAP_INDEX_OFFSET == 40);
const _: () = assert!(MAP_MASK_OFFSET == 48);
const _: () = assert!(MAP_EPOCH_OFFSET == 52);
const _: () = assert!(MAP_SIZE == 64);

pub const MAP_RECORD_KEY_OFFSET: usize = offset_of!(MapRecord, key);
pub const MAP_RECORD_VALUE_OFFSET: usize = offset_of!(MapRecord, value);
pub const MAP_RECORD_SIZE: usize = size_of::<MapRecord>();

const _: () = assert!(MAP_RECORD_KEY_OFFSET == 0);
const _: () = assert!(MAP_RECORD_VALUE_OFFSET == 16);
const _: () = assert!(MAP_RECORD_SIZE == 32);

pub const MAP_ENTRIES_CAPACITY_OFFSET: usize = offset_of!(MapEntriesObject, capacity);

const _: () = assert!(MAP_ENTRIES_CAPACITY_OFFSET == 8);
const _: () = assert!(MAP_ENTRIES_RECORDS_OFFSET == 16);

pub const MAP_INDEX_SLOT_COUNT_OFFSET: usize = offset_of!(MapIndexObject, slot_count);

const _: () = assert!(MAP_INDEX_SLOT_COUNT_OFFSET == 8);
const _: () = assert!(MAP_INDEX_SLOTS_OFFSET == 16);

// ============================================================================
// Bytes, Cell, Future, Tuple, BigInt
// ============================================================================

pub const BYTES_LEN_OFFSET: usize = offset_of!(BytesObject, len);
pub const BYTES_TEXT_OFFSET: usize = BytesObject::TEXT_OFFSET;
pub const BYTES_SIZE: usize = size_of::<BytesObject>();

const _: () = assert!(BYTES_LEN_OFFSET == 8);
const _: () = assert!(BYTES_TEXT_OFFSET == 16);
const _: () = assert!(BYTES_SIZE == 32);

pub const CELL_VALUE_OFFSET: usize = offset_of!(CellObject, value);
pub const CELL_SIZE: usize = size_of::<CellObject>();

const _: () = assert!(CELL_VALUE_OFFSET == 16);
const _: () = assert!(CELL_SIZE == 32);

pub const FUTURE_IDENTITY_ID_OFFSET: usize = offset_of!(FutureObject, identity_id);
pub const FUTURE_STATE_OFFSET: usize = offset_of!(FutureObject, state);
pub const FUTURE_VALUE_OFFSET: usize = offset_of!(FutureObject, value);
pub const FUTURE_TASK_OFFSET: usize = offset_of!(FutureObject, task);
pub const FUTURE_FLAGS_OFFSET: usize = offset_of!(FutureObject, flags);
pub const FUTURE_TRACE_OFFSET: usize = offset_of!(FutureObject, trace);
pub const FUTURE_TY_OFFSET: usize = offset_of!(FutureObject, ty);
pub const FUTURE_SIZE: usize = size_of::<FutureObject>();

const _: () = assert!(FUTURE_IDENTITY_ID_OFFSET == 4);
const _: () = assert!(FUTURE_STATE_OFFSET == 8);
const _: () = assert!(FUTURE_VALUE_OFFSET == 16);
const _: () = assert!(FUTURE_TASK_OFFSET == 32);
const _: () = assert!(FUTURE_FLAGS_OFFSET == 40);
const _: () = assert!(FUTURE_TRACE_OFFSET == 48);
const _: () = assert!(FUTURE_TY_OFFSET == 56);
const _: () = assert!(FUTURE_SIZE == 64);

pub const TUPLE_LEN_OFFSET: usize = offset_of!(TupleObject, len);
pub const TUPLE_SLOT_TY_OFFSET: usize = offset_of!(TupleSlot, ty);
pub const TUPLE_SLOT_VALUE_OFFSET: usize = offset_of!(TupleSlot, value);
pub const TUPLE_SLOT_SIZE: usize = size_of::<TupleSlot>();

const _: () = assert!(TUPLE_LEN_OFFSET == 4);
const _: () = assert!(TUPLE_DATA_OFFSET == 16);
const _: () = assert!(TUPLE_SLOT_TY_OFFSET == 0);
const _: () = assert!(TUPLE_SLOT_VALUE_OFFSET == 16);
const _: () = assert!(TUPLE_SLOT_SIZE == 32);

pub const BIGINT_LIMB_COUNT_OFFSET: usize = offset_of!(BigIntObject, limb_count);

const _: () = assert!(BIGINT_LIMB_COUNT_OFFSET == 8);
const _: () = assert!(BIGINT_LIMBS_OFFSET == 16);

// ============================================================================
// Callables (Common `entry` at +8)
// ============================================================================

pub const CALLABLE_ENTRY_OFFSET: usize = 8;

pub const CLOSURE_LAYOUT_OFFSET: usize = offset_of!(ClosureObject, layout);
pub const CLOSURE_ENTRY_OFFSET: usize = offset_of!(ClosureObject, entry);
pub const CLOSURE_FUNCTION_OFFSET: usize = offset_of!(ClosureObject, function);
pub const CLOSURE_IDENTITY_ID_OFFSET: usize = offset_of!(ClosureObject, identity_id);
pub const CLOSURE_CAPTURE_SIZE: usize = size_of::<ClosureCapture>();

const _: () = assert!(CLOSURE_LAYOUT_OFFSET == 2);
const _: () = assert!(CLOSURE_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(CLOSURE_FUNCTION_OFFSET == 16);
const _: () = assert!(CLOSURE_IDENTITY_ID_OFFSET == 24);
const _: () = assert!(CLOSURE_CAPTURES_OFFSET == 32);
const _: () = assert!(CLOSURE_CAPTURE_SIZE == 8);

pub const BOUND_METHOD_LAYOUT_OFFSET: usize = offset_of!(BoundMethodObject, layout);
pub const BOUND_METHOD_ENTRY_OFFSET: usize = offset_of!(BoundMethodObject, entry);
pub const BOUND_METHOD_FUNCTION_OFFSET: usize = offset_of!(BoundMethodObject, function);
pub const BOUND_METHOD_RECEIVER_OFFSET: usize = offset_of!(BoundMethodObject, receiver);

const _: () = assert!(BOUND_METHOD_LAYOUT_OFFSET == 2);
const _: () = assert!(BOUND_METHOD_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(BOUND_METHOD_FUNCTION_OFFSET == 16);
const _: () = assert!(BOUND_METHOD_RECEIVER_OFFSET == 32);
const _: () = assert!(BOUND_METHOD_TYPE_ARGS_OFFSET == 48);

pub const RAW_FUNCTION_LAYOUT_OFFSET: usize = offset_of!(RawFunctionObject, layout);
pub const RAW_FUNCTION_ENTRY_OFFSET: usize = offset_of!(RawFunctionObject, entry);

const _: () = assert!(RAW_FUNCTION_LAYOUT_OFFSET == 2);
const _: () = assert!(RAW_FUNCTION_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);

pub const REALIZED_FUNCTION_LAYOUT_OFFSET: usize = offset_of!(RealizedFunctionObject, layout);
pub const REALIZED_FUNCTION_ENTRY_OFFSET: usize = offset_of!(RealizedFunctionObject, entry);
pub const REALIZED_FUNCTION_FUNCTION_OFFSET: usize = offset_of!(RealizedFunctionObject, function);

const _: () = assert!(REALIZED_FUNCTION_LAYOUT_OFFSET == 2);
const _: () = assert!(REALIZED_FUNCTION_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(REALIZED_FUNCTION_FUNCTION_OFFSET == 16);
const _: () = assert!(REALIZED_FUNCTION_TYPE_ARGS_OFFSET == 24);

pub const HOST_CLOSURE_LAYOUT_OFFSET: usize = offset_of!(HostClosureObject, layout);
pub const HOST_CLOSURE_ENTRY_OFFSET: usize = offset_of!(HostClosureObject, entry);

const _: () = assert!(HOST_CLOSURE_LAYOUT_OFFSET == 2);
const _: () = assert!(HOST_CLOSURE_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
