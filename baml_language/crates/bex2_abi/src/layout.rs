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
    ArrayObject, BoundMethodObject, BytesObject, CellObject, ClosureObject, EnumVariantObject,
    FutureObject, InstanceObject, MapEntriesObject, MapIndexObject, MapObject, ObjectHeader,
    RawFunctionObject, RustInstanceObject, SmallStringObject, StringObject, StringSliceObject,
    TupleObject, TupleSlot, Value,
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
// Object Header
// ============================================================================

pub const OBJECT_HEADER_LAYOUT_OFFSET: usize = offset_of!(ObjectHeader, layout);

const _: () = assert!(OBJECT_HEADER_LAYOUT_OFFSET == 0);

// ============================================================================
// InstanceObject & RustInstanceObject
// ============================================================================

pub const INSTANCE_TYPE_ARGS_OFFSET: usize = offset_of!(InstanceObject, type_args);
pub const INSTANCE_TYPE_TAG_OFFSET: usize = offset_of!(InstanceObject, type_tag);
pub const INSTANCE_CLASS_OFFSET: usize = offset_of!(InstanceObject, class);
pub const INSTANCE_IDENTITY_ID_OFFSET: usize = offset_of!(InstanceObject, identity_id);

const _: () = assert!(INSTANCE_TYPE_ARGS_OFFSET == 2);
const _: () = assert!(INSTANCE_TYPE_TAG_OFFSET == 8);
const _: () = assert!(INSTANCE_CLASS_OFFSET == 16);
const _: () = assert!(INSTANCE_IDENTITY_ID_OFFSET == 24);
const _: () = assert!(INSTANCE_SLOTS_OFFSET == 32);

pub const RUST_INSTANCE_TYPE_ARGS_OFFSET: usize = offset_of!(RustInstanceObject, type_args);
pub const RUST_INSTANCE_TYPE_TAG_OFFSET: usize = offset_of!(RustInstanceObject, type_tag);

const _: () = assert!(RUST_INSTANCE_TYPE_ARGS_OFFSET == 2);
const _: () = assert!(RUST_INSTANCE_TYPE_TAG_OFFSET == 8);
const _: () = assert!(RUST_INSTANCE_SLOTS_OFFSET == 48);

// ============================================================================
// EnumVariantObject
// ============================================================================

pub const ENUM_VARIANT_INDEX_OFFSET: usize = offset_of!(EnumVariantObject, index);

const _: () = assert!(ENUM_VARIANT_INDEX_OFFSET == 4);

// ============================================================================
// ArrayObject & ArrayStorageObject
// ============================================================================

pub const ARRAY_LEN_OFFSET: usize = offset_of!(ArrayObject, len);
pub const ARRAY_PTR_OFFSET: usize = offset_of!(ArrayObject, ptr);

const _: () = assert!(ARRAY_LEN_OFFSET == 16);
const _: () = assert!(ARRAY_PTR_OFFSET == 24);

const _: () = assert!(ARRAY_STORAGE_DATA_OFFSET == 16);

// ============================================================================
// MapObject, MapEntriesObject, MapRecord, MapIndexObject
// ============================================================================

pub const MAP_LEN_OFFSET: usize = offset_of!(MapObject, len);

const _: () = assert!(MAP_LEN_OFFSET == 24);

pub const MAP_ENTRIES_CAPACITY_OFFSET: usize = offset_of!(MapEntriesObject, capacity);

const _: () = assert!(MAP_ENTRIES_CAPACITY_OFFSET == 8);
const _: () = assert!(MAP_ENTRIES_RECORDS_OFFSET == 16);

pub const MAP_INDEX_SLOT_COUNT_OFFSET: usize = offset_of!(MapIndexObject, slot_count);

const _: () = assert!(MAP_INDEX_SLOT_COUNT_OFFSET == 8);
const _: () = assert!(MAP_INDEX_SLOTS_OFFSET == 16);

// ============================================================================
// String Layouts (SmallString, String, StringSlice)
// ============================================================================

pub const SMALL_STRING_LEN_OFFSET: usize = offset_of!(SmallStringObject, len);
pub const SMALL_STRING_SIZE: usize = size_of::<SmallStringObject>();
pub const STRING_BYTE_LEN_OFFSET: usize = offset_of!(StringObject, byte_len);
pub const STRING_SLICE_BYTE_LEN_OFFSET: usize = offset_of!(StringSliceObject, byte_len);

const _: () = assert!(SMALL_STRING_LEN_OFFSET == 2);
const _: () = assert!(SMALL_STRING_SIZE == 32);
const _: () = assert!(STRING_BYTE_LEN_OFFSET == 8);
const _: () = assert!(STRING_SLICE_BYTE_LEN_OFFSET == 8);

// ============================================================================
// Bytes, Cell, Future, Tuple, BigInt
// ============================================================================

pub const BYTES_LEN_OFFSET: usize = offset_of!(BytesObject, len);

const _: () = assert!(BYTES_LEN_OFFSET == 8);

pub const CELL_VALUE_OFFSET: usize = offset_of!(CellObject, value);

const _: () = assert!(CELL_VALUE_OFFSET == 16);

pub const FUTURE_STATE_OFFSET: usize = offset_of!(FutureObject, state);
pub const FUTURE_VALUE_OFFSET: usize = offset_of!(FutureObject, value);

const _: () = assert!(FUTURE_STATE_OFFSET == 8);
const _: () = assert!(FUTURE_VALUE_OFFSET == 16);

pub const TUPLE_LEN_OFFSET: usize = offset_of!(TupleObject, len);
pub const TUPLE_SLOT_VALUE_OFFSET: usize = offset_of!(TupleSlot, value);
pub const TUPLE_SLOT_SIZE: usize = size_of::<TupleSlot>();

const _: () = assert!(TUPLE_LEN_OFFSET == 4);
const _: () = assert!(TUPLE_DATA_OFFSET == 16);
const _: () = assert!(TUPLE_SLOT_VALUE_OFFSET == 16);
const _: () = assert!(TUPLE_SLOT_SIZE == 32);

const _: () = assert!(BIGINT_LIMBS_OFFSET == 16);

// ============================================================================
// Callables (Common `entry` at +8)
// ============================================================================

pub const CALLABLE_ENTRY_OFFSET: usize = 8;

pub const CLOSURE_ENTRY_OFFSET: usize = offset_of!(ClosureObject, entry);

const _: () = assert!(CLOSURE_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(CLOSURE_CAPTURES_OFFSET == 32);

pub const BOUND_METHOD_ENTRY_OFFSET: usize = offset_of!(BoundMethodObject, entry);
pub const BOUND_METHOD_RECEIVER_OFFSET: usize = offset_of!(BoundMethodObject, receiver);

const _: () = assert!(BOUND_METHOD_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(BOUND_METHOD_RECEIVER_OFFSET == 32);
const _: () = assert!(BOUND_METHOD_TYPE_ARGS_OFFSET == 48);

pub const RAW_FUNCTION_ENTRY_OFFSET: usize = offset_of!(RawFunctionObject, entry);

const _: () = assert!(RAW_FUNCTION_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);

const _: () = assert!(REALIZED_FUNCTION_TYPE_ARGS_OFFSET == 24);
