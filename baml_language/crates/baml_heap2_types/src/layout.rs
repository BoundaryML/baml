//! Compile-time pinned byte sizes, alignments, field offsets, and runtime constants
//! for codegen and assembly consumers.

use core::mem::{align_of, offset_of, size_of};

pub use crate::abi::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SIZE, ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET,
    OS_WORKER_ALLOCATION_BUFFER_SIZE_OFFSET, OS_WORKER_ALLOCATION_CURSOR_OFFSET,
    OS_WORKER_ALLOCATION_LIMIT_OFFSET, OS_WORKER_ANCHOR_HEAD_OFFSET, OS_WORKER_CURRENT_TASK_OFFSET,
    OS_WORKER_GLOBALS_LEN_OFFSET, OS_WORKER_GLOBALS_PTR_OFFSET, OS_WORKER_HAS_EXCEPTION_OFFSET,
    OS_WORKER_HEADER_SIZE, OS_WORKER_ID_OFFSET, OS_WORKER_PARK_FLAGS_OFFSET,
    OS_WORKER_RUNTIME_OFFSET, OS_WORKER_RUST_DEPTH_OFFSET, OS_WORKER_SAFEPOINT_STATE_OFFSET,
    OS_WORKER_SCHEDULER_SP_OFFSET, OS_WORKER_SCHEDULER_TEB_SAVE_OFFSET,
    OS_WORKER_STACK_LIMIT_OFFSET, OS_WORKER_TELEMETRY_STATE_OFFSET,
    OS_WORKER_THROWN_CONTEXT_OFFSET, OS_WORKER_THROWN_VALUE_OFFSET,
};
use crate::{
    ArrayObject, ArrayStorageObject, BigIntObject, BoundMethodObject, BytesObject, CellObject,
    ClassObject, ClosureObject, EnumVariantObject, FutureObject, HostClosureObject, InstanceObject,
    MapEntriesObject, MapIndexObject, MapObject, MapRecord, Object, ObjectHeader,
    RawFunctionObject, RealizedFunctionObject, RustInstanceObject, SmolStringObject, StringObject,
    StringSliceObject, TombstoneObject, TupleObject, TupleSlot, Value,
};

// ============================================================================
// Core Word / Value / Alignment Constants
// ============================================================================

/// Machine word size on all supported 64-bit targets.
pub const WORD_SIZE: usize = 8;

/// Byte size of a uniform [`Value`] slot.
pub const VALUE_SIZE: usize = 16;

/// Byte alignment of a uniform [`Value`] slot and every heap object.
pub const VALUE_ALIGN: usize = 16;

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

// ============================================================================
// GC & Runtime Sentinel Flags
// ============================================================================

/// Bit 0 of a stack-map slot offset: clear = 8-byte pointer word, set = 16-byte [`Value`].
pub const STACK_MAP_VALUE: usize = 1;

/// Bit 0 of a registered runtime root slot address: clear = `*mut *mut u8`, set = `*mut Value`.
pub const ROOT_IS_VALUE: usize = 1;

/// [`crate::OSWorkerHeader::safepoint_state`] base states and hold flag.
pub const SAFEPOINT_RUNNING_BAML: u32 = 0;
pub const SAFEPOINT_IN_NATIVE: u32 = 1;
pub const SAFEPOINT_AT_SAFEPOINT: u32 = 2;
pub const SAFEPOINT_IDLE: u32 = 3;
pub const SAFEPOINT_STW_HOLD: u32 = 1 << 3;

// ============================================================================
// Value Offsets
// ============================================================================

pub const VALUE_HEADER_OFFSET: usize = offset_of!(Value, header);
pub const VALUE_PAYLOAD_OFFSET: usize = offset_of!(Value, payload);

const _: () = assert!(VALUE_HEADER_OFFSET == 0);
const _: () = assert!(VALUE_PAYLOAD_OFFSET == 8);
const _: () = assert!(size_of::<Value>() == VALUE_SIZE);
const _: () = assert!(align_of::<Value>() == VALUE_ALIGN);

// ============================================================================
// Object Header & Tombstone
// ============================================================================

pub const OBJECT_HEADER_OFFSET: usize = offset_of!(Object, header);
pub const OBJECT_HEADER_LAYOUT_OFFSET: usize = offset_of!(ObjectHeader, layout);
pub const OBJECT_HEADER_FLAGS_OFFSET: usize = offset_of!(ObjectHeader, flags);
pub const OBJECT_HEADER_SIZE: usize = size_of::<ObjectHeader>();

const _: () = assert!(OBJECT_HEADER_OFFSET == 0);
const _: () = assert!(OBJECT_HEADER_LAYOUT_OFFSET == 0);
const _: () = assert!(OBJECT_HEADER_FLAGS_OFFSET == 1);
const _: () = assert!(OBJECT_HEADER_SIZE == 2);

pub const TOMBSTONE_HEADER_OFFSET: usize = offset_of!(TombstoneObject, header);
pub const TOMBSTONE_FORWARD_OFFSET: usize = offset_of!(TombstoneObject, forward);
pub const TOMBSTONE_SIZE: usize = size_of::<TombstoneObject>();

const _: () = assert!(TOMBSTONE_HEADER_OFFSET == 0);
const _: () = assert!(TOMBSTONE_FORWARD_OFFSET == 8);
const _: () = assert!(TOMBSTONE_SIZE == 16);

// ============================================================================
// InstanceObject & RustInstanceObject
// ============================================================================

pub const INSTANCE_HEADER_OFFSET: usize = offset_of!(InstanceObject, header);
pub const INSTANCE_TYPE_ARGS_OFFSET: usize = offset_of!(InstanceObject, type_args);
pub const INSTANCE_FIELDS_OFFSET: usize = offset_of!(InstanceObject, fields);
pub const INSTANCE_TYPE_TAG_OFFSET: usize = offset_of!(InstanceObject, type_tag);
pub const INSTANCE_CLASS_OFFSET: usize = offset_of!(InstanceObject, class);
pub const INSTANCE_IDENTITY_ID_OFFSET: usize = offset_of!(InstanceObject, identity_id);
pub const INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(InstanceObject, slots);

const _: () = assert!(INSTANCE_HEADER_OFFSET == 0);
const _: () = assert!(INSTANCE_TYPE_ARGS_OFFSET == 2);
const _: () = assert!(INSTANCE_FIELDS_OFFSET == 4);
const _: () = assert!(INSTANCE_TYPE_TAG_OFFSET == 8);
const _: () = assert!(INSTANCE_CLASS_OFFSET == 16);
const _: () = assert!(INSTANCE_IDENTITY_ID_OFFSET == 24);
const _: () = assert!(INSTANCE_SLOTS_OFFSET == 32);

pub const RUST_INSTANCE_HEADER_OFFSET: usize = offset_of!(RustInstanceObject, header);
pub const RUST_INSTANCE_TYPE_ARGS_OFFSET: usize = offset_of!(RustInstanceObject, type_args);
pub const RUST_INSTANCE_TYPE_TAG_OFFSET: usize = offset_of!(RustInstanceObject, type_tag);
pub const RUST_INSTANCE_CLASS_OFFSET: usize = offset_of!(RustInstanceObject, class);
pub const RUST_INSTANCE_PAYLOAD_OFFSET: usize = offset_of!(RustInstanceObject, payload);
pub const RUST_INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(RustInstanceObject, slots);

const _: () = assert!(RUST_INSTANCE_HEADER_OFFSET == 0);
const _: () = assert!(RUST_INSTANCE_TYPE_ARGS_OFFSET == 2);
const _: () = assert!(RUST_INSTANCE_TYPE_TAG_OFFSET == 8);
const _: () = assert!(RUST_INSTANCE_CLASS_OFFSET == 16);
const _: () = assert!(RUST_INSTANCE_PAYLOAD_OFFSET == 24);
const _: () = assert!(RUST_INSTANCE_SLOTS_OFFSET == 40);

// ============================================================================
// ClassObject & EnumVariantObject
// ============================================================================

pub const CLASS_HEADER_OFFSET: usize = offset_of!(ClassObject, header);
pub const CLASS_FIELD_COUNT_OFFSET: usize = offset_of!(ClassObject, field_count);
pub const CLASS_TYPE_ARGS_OFFSET: usize = offset_of!(ClassObject, type_args);
pub const CLASS_KIND_OFFSET: usize = offset_of!(ClassObject, kind);
pub const CLASS_TYPE_TAG_OFFSET: usize = offset_of!(ClassObject, type_tag);
pub const CLASS_NAME_OFFSET: usize = offset_of!(ClassObject, name);
pub const CLASS_HOOKS_OFFSET: usize = offset_of!(ClassObject, hooks);
pub const CLASS_FIELDS_OFFSET: usize = tail_offset_of!(ClassObject, fields);

const _: () = assert!(CLASS_HEADER_OFFSET == 0);
const _: () = assert!(CLASS_FIELD_COUNT_OFFSET == 2);
const _: () = assert!(CLASS_TYPE_ARGS_OFFSET == 4);
const _: () = assert!(CLASS_KIND_OFFSET == 6);
const _: () = assert!(CLASS_TYPE_TAG_OFFSET == 8);
const _: () = assert!(CLASS_NAME_OFFSET == 16);

pub const ENUM_VARIANT_HEADER_OFFSET: usize = offset_of!(EnumVariantObject, header);
pub const ENUM_VARIANT_INDEX_OFFSET: usize = offset_of!(EnumVariantObject, index);
pub const ENUM_VARIANT_TYPE_TAG_OFFSET: usize = offset_of!(EnumVariantObject, type_tag);
pub const ENUM_VARIANT_OWNER_OFFSET: usize = offset_of!(EnumVariantObject, owner);
pub const ENUM_VARIANT_NAME_OFFSET: usize = offset_of!(EnumVariantObject, name);

const _: () = assert!(ENUM_VARIANT_HEADER_OFFSET == 0);
const _: () = assert!(ENUM_VARIANT_INDEX_OFFSET == 4);
const _: () = assert!(ENUM_VARIANT_TYPE_TAG_OFFSET == 8);
const _: () = assert!(ENUM_VARIANT_OWNER_OFFSET == 16);
const _: () = assert!(ENUM_VARIANT_NAME_OFFSET == 24);

// ============================================================================
// String Layouts (SmolString, String, StringSlice)
// ============================================================================

pub const SMOL_STRING_HEADER_OFFSET: usize = offset_of!(SmolStringObject, header);
pub const SMOL_STRING_LEN_OFFSET: usize = offset_of!(SmolStringObject, len);
pub const SMOL_STRING_TEXT_OFFSET: usize = offset_of!(SmolStringObject, text);
pub const SMOL_STRING_SIZE: usize = size_of::<SmolStringObject>();

const _: () = assert!(SMOL_STRING_HEADER_OFFSET == 0);
const _: () = assert!(SMOL_STRING_LEN_OFFSET == 2);
const _: () = assert!(SMOL_STRING_TEXT_OFFSET == 3);
const _: () = assert!(SMOL_STRING_SIZE == 32);

pub const STRING_HEADER_OFFSET: usize = offset_of!(StringObject, header);
pub const STRING_HASH_OFFSET: usize = offset_of!(StringObject, hash);
pub const STRING_BYTE_LEN_OFFSET: usize = offset_of!(StringObject, byte_len);
pub const STRING_CHAR_LEN_OFFSET: usize = offset_of!(StringObject, char_len);
pub const STRING_TEXT_OFFSET: usize = offset_of!(StringObject, text);
pub const STRING_SIZE: usize = size_of::<StringObject>();

const _: () = assert!(STRING_HEADER_OFFSET == 0);
const _: () = assert!(STRING_HASH_OFFSET == 4);
const _: () = assert!(STRING_BYTE_LEN_OFFSET == 8);
const _: () = assert!(STRING_CHAR_LEN_OFFSET == 16);
const _: () = assert!(STRING_TEXT_OFFSET == 24);
const _: () = assert!(STRING_SIZE == 32);

pub const STRING_SLICE_HEADER_OFFSET: usize = offset_of!(StringSliceObject, header);
pub const STRING_SLICE_HASH_OFFSET: usize = offset_of!(StringSliceObject, hash);
pub const STRING_SLICE_BYTE_LEN_OFFSET: usize = offset_of!(StringSliceObject, byte_len);
pub const STRING_SLICE_CHAR_LEN_OFFSET: usize = offset_of!(StringSliceObject, char_len);
pub const STRING_SLICE_TEXT_OFFSET: usize = offset_of!(StringSliceObject, text);
pub const STRING_SLICE_OFFSET_OFFSET: usize = offset_of!(StringSliceObject, offset);
pub const STRING_SLICE_SIZE: usize = size_of::<StringSliceObject>();

const _: () = assert!(STRING_SLICE_HEADER_OFFSET == 0);
const _: () = assert!(STRING_SLICE_HASH_OFFSET == 4);
const _: () = assert!(STRING_SLICE_BYTE_LEN_OFFSET == 8);
const _: () = assert!(STRING_SLICE_CHAR_LEN_OFFSET == 12);
const _: () = assert!(STRING_SLICE_TEXT_OFFSET == 16);
const _: () = assert!(STRING_SLICE_OFFSET_OFFSET == 24);
const _: () = assert!(STRING_SLICE_SIZE == 32);

// ============================================================================
// ArrayObject & ArrayStorageObject
// ============================================================================

pub const ARRAY_HEADER_OFFSET: usize = offset_of!(ArrayObject, header);
pub const ARRAY_TY_OFFSET: usize = offset_of!(ArrayObject, ty);
pub const ARRAY_LEN_OFFSET: usize = offset_of!(ArrayObject, len);
pub const ARRAY_PTR_OFFSET: usize = offset_of!(ArrayObject, ptr);
pub const ARRAY_SIZE: usize = size_of::<ArrayObject>();

const _: () = assert!(ARRAY_HEADER_OFFSET == 0);
const _: () = assert!(ARRAY_TY_OFFSET == 8);
const _: () = assert!(ARRAY_LEN_OFFSET == 16);
const _: () = assert!(ARRAY_PTR_OFFSET == 24);
const _: () = assert!(ARRAY_SIZE == 32);

pub const ARRAY_STORAGE_HEADER_OFFSET: usize = offset_of!(ArrayStorageObject, header);
pub const ARRAY_STORAGE_CAPACITY_OFFSET: usize = offset_of!(ArrayStorageObject, capacity);
pub const ARRAY_STORAGE_DATA_OFFSET: usize = tail_offset_of!(ArrayStorageObject, data);

const _: () = assert!(ARRAY_STORAGE_HEADER_OFFSET == 0);
const _: () = assert!(ARRAY_STORAGE_CAPACITY_OFFSET == 8);
const _: () = assert!(ARRAY_STORAGE_DATA_OFFSET == 16);

// ============================================================================
// MapObject, MapEntriesObject, MapRecord, MapIndexObject
// ============================================================================

pub const MAP_HEADER_OFFSET: usize = offset_of!(MapObject, header);
pub const MAP_KEY_TY_OFFSET: usize = offset_of!(MapObject, key_ty);
pub const MAP_VALUE_TY_OFFSET: usize = offset_of!(MapObject, value_ty);
pub const MAP_LEN_OFFSET: usize = offset_of!(MapObject, len);
pub const MAP_USED_OFFSET: usize = offset_of!(MapObject, used);
pub const MAP_ENTRIES_OFFSET: usize = offset_of!(MapObject, entries);
pub const MAP_INDEX_OFFSET: usize = offset_of!(MapObject, index);
pub const MAP_MASK_OFFSET: usize = offset_of!(MapObject, mask);
pub const MAP_EPOCH_OFFSET: usize = offset_of!(MapObject, epoch);
pub const MAP_SIZE: usize = size_of::<MapObject>();

const _: () = assert!(MAP_HEADER_OFFSET == 0);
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

pub const MAP_ENTRIES_HEADER_OFFSET: usize = offset_of!(MapEntriesObject, header);
pub const MAP_ENTRIES_CAPACITY_OFFSET: usize = offset_of!(MapEntriesObject, capacity);
pub const MAP_ENTRIES_RECORDS_OFFSET: usize = tail_offset_of!(MapEntriesObject, records);

const _: () = assert!(MAP_ENTRIES_HEADER_OFFSET == 0);
const _: () = assert!(MAP_ENTRIES_CAPACITY_OFFSET == 8);
const _: () = assert!(MAP_ENTRIES_RECORDS_OFFSET == 16);

pub const MAP_INDEX_HEADER_OFFSET: usize = offset_of!(MapIndexObject, header);
pub const MAP_INDEX_SLOT_COUNT_OFFSET: usize = offset_of!(MapIndexObject, slot_count);
pub const MAP_INDEX_SLOTS_OFFSET: usize = tail_offset_of!(MapIndexObject, slots);

const _: () = assert!(MAP_INDEX_HEADER_OFFSET == 0);
const _: () = assert!(MAP_INDEX_SLOT_COUNT_OFFSET == 8);
const _: () = assert!(MAP_INDEX_SLOTS_OFFSET == 16);

// ============================================================================
// Bytes, Cell, Future, Tuple, BigInt
// ============================================================================

pub const BYTES_HEADER_OFFSET: usize = offset_of!(BytesObject, header);
pub const BYTES_LEN_OFFSET: usize = offset_of!(BytesObject, len);
pub const BYTES_TEXT_OFFSET: usize = offset_of!(BytesObject, text);
pub const BYTES_SIZE: usize = size_of::<BytesObject>();

const _: () = assert!(BYTES_HEADER_OFFSET == 0);
const _: () = assert!(BYTES_LEN_OFFSET == 8);
const _: () = assert!(BYTES_TEXT_OFFSET == 16);
const _: () = assert!(BYTES_SIZE == 32);

pub const CELL_HEADER_OFFSET: usize = offset_of!(CellObject, header);
pub const CELL_VALUE_OFFSET: usize = offset_of!(CellObject, value);
pub const CELL_SIZE: usize = size_of::<CellObject>();

const _: () = assert!(CELL_HEADER_OFFSET == 0);
const _: () = assert!(CELL_VALUE_OFFSET == 16);
const _: () = assert!(CELL_SIZE == 32);

pub const FUTURE_HEADER_OFFSET: usize = offset_of!(FutureObject, header);
pub const FUTURE_IDENTITY_ID_OFFSET: usize = offset_of!(FutureObject, identity_id);
pub const FUTURE_STATE_OFFSET: usize = offset_of!(FutureObject, state);
pub const FUTURE_VALUE_OFFSET: usize = offset_of!(FutureObject, value);
pub const FUTURE_TASK_OFFSET: usize = offset_of!(FutureObject, task);
pub const FUTURE_FLAGS_OFFSET: usize = offset_of!(FutureObject, flags);
pub const FUTURE_TRACE_OFFSET: usize = offset_of!(FutureObject, trace);
pub const FUTURE_WAITERS_OFFSET: usize = offset_of!(FutureObject, waiters);
pub const FUTURE_SIZE: usize = size_of::<FutureObject>();

const _: () = assert!(FUTURE_HEADER_OFFSET == 0);
const _: () = assert!(FUTURE_IDENTITY_ID_OFFSET == 4);
const _: () = assert!(FUTURE_STATE_OFFSET == 8);
const _: () = assert!(FUTURE_VALUE_OFFSET == 16);
const _: () = assert!(FUTURE_TASK_OFFSET == 32);
const _: () = assert!(FUTURE_FLAGS_OFFSET == 40);
const _: () = assert!(FUTURE_TRACE_OFFSET == 48);
const _: () = assert!(FUTURE_WAITERS_OFFSET == 56);
const _: () = assert!(FUTURE_SIZE == 64);

pub const TUPLE_HEADER_OFFSET: usize = offset_of!(TupleObject, header);
pub const TUPLE_LEN_OFFSET: usize = offset_of!(TupleObject, len);
pub const TUPLE_DATA_OFFSET: usize = tail_offset_of!(TupleObject, data);
pub const TUPLE_SLOT_TY_OFFSET: usize = offset_of!(TupleSlot, ty);
pub const TUPLE_SLOT_VALUE_OFFSET: usize = offset_of!(TupleSlot, value);
pub const TUPLE_SLOT_SIZE: usize = size_of::<TupleSlot>();

const _: () = assert!(TUPLE_HEADER_OFFSET == 0);
const _: () = assert!(TUPLE_LEN_OFFSET == 4);
const _: () = assert!(TUPLE_DATA_OFFSET == 16);
const _: () = assert!(TUPLE_SLOT_TY_OFFSET == 0);
const _: () = assert!(TUPLE_SLOT_VALUE_OFFSET == 16);
const _: () = assert!(TUPLE_SLOT_SIZE == 32);

pub const BIGINT_HEADER_OFFSET: usize = offset_of!(BigIntObject, header);
pub const BIGINT_LIMB_COUNT_OFFSET: usize = offset_of!(BigIntObject, limb_count);
pub const BIGINT_LIMBS_OFFSET: usize = tail_offset_of!(BigIntObject, limbs);

const _: () = assert!(BIGINT_HEADER_OFFSET == 0);
const _: () = assert!(BIGINT_LIMB_COUNT_OFFSET == 8);
const _: () = assert!(BIGINT_LIMBS_OFFSET == 16);

// ============================================================================
// Callables (Common `entry` at +8)
// ============================================================================

pub const CALLABLE_ENTRY_OFFSET: usize = 8;

pub const CLOSURE_HEADER_OFFSET: usize = offset_of!(ClosureObject, header);
pub const CLOSURE_LAYOUT_OFFSET: usize = offset_of!(ClosureObject, layout);
pub const CLOSURE_ENTRY_OFFSET: usize = offset_of!(ClosureObject, entry);
pub const CLOSURE_FUNCTION_OFFSET: usize = offset_of!(ClosureObject, function);
pub const CLOSURE_CAPTURE_COUNT_OFFSET: usize = offset_of!(ClosureObject, capture_count);
pub const CLOSURE_CAPTURES_OFFSET: usize = tail_offset_of!(ClosureObject, captures);

const _: () = assert!(CLOSURE_HEADER_OFFSET == 0);
const _: () = assert!(CLOSURE_LAYOUT_OFFSET == 2);
const _: () = assert!(CLOSURE_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(CLOSURE_FUNCTION_OFFSET == 16);
const _: () = assert!(CLOSURE_CAPTURE_COUNT_OFFSET == 24);
const _: () = assert!(CLOSURE_CAPTURES_OFFSET == 32);

pub const BOUND_METHOD_HEADER_OFFSET: usize = offset_of!(BoundMethodObject, header);
pub const BOUND_METHOD_LAYOUT_OFFSET: usize = offset_of!(BoundMethodObject, layout);
pub const BOUND_METHOD_ENTRY_OFFSET: usize = offset_of!(BoundMethodObject, entry);
pub const BOUND_METHOD_FUNCTION_OFFSET: usize = offset_of!(BoundMethodObject, function);
pub const BOUND_METHOD_RECEIVER_OFFSET: usize = offset_of!(BoundMethodObject, receiver);
pub const BOUND_METHOD_TYPE_ARGS_OFFSET: usize = tail_offset_of!(BoundMethodObject, type_args);

const _: () = assert!(BOUND_METHOD_HEADER_OFFSET == 0);
const _: () = assert!(BOUND_METHOD_LAYOUT_OFFSET == 2);
const _: () = assert!(BOUND_METHOD_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(BOUND_METHOD_FUNCTION_OFFSET == 16);
const _: () = assert!(BOUND_METHOD_RECEIVER_OFFSET == 32);
const _: () = assert!(BOUND_METHOD_TYPE_ARGS_OFFSET == 48);

pub const RAW_FUNCTION_HEADER_OFFSET: usize = offset_of!(RawFunctionObject, header);
pub const RAW_FUNCTION_LAYOUT_OFFSET: usize = offset_of!(RawFunctionObject, layout);
pub const RAW_FUNCTION_ENTRY_OFFSET: usize = offset_of!(RawFunctionObject, entry);

const _: () = assert!(RAW_FUNCTION_HEADER_OFFSET == 0);
const _: () = assert!(RAW_FUNCTION_LAYOUT_OFFSET == 2);
const _: () = assert!(RAW_FUNCTION_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);

pub const REALIZED_FUNCTION_HEADER_OFFSET: usize = offset_of!(RealizedFunctionObject, header);
pub const REALIZED_FUNCTION_LAYOUT_OFFSET: usize = offset_of!(RealizedFunctionObject, layout);
pub const REALIZED_FUNCTION_ENTRY_OFFSET: usize = offset_of!(RealizedFunctionObject, entry);
pub const REALIZED_FUNCTION_FUNCTION_OFFSET: usize = offset_of!(RealizedFunctionObject, function);
pub const REALIZED_FUNCTION_TYPE_ARGS_OFFSET: usize =
    tail_offset_of!(RealizedFunctionObject, type_args);

const _: () = assert!(REALIZED_FUNCTION_HEADER_OFFSET == 0);
const _: () = assert!(REALIZED_FUNCTION_LAYOUT_OFFSET == 2);
const _: () = assert!(REALIZED_FUNCTION_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
const _: () = assert!(REALIZED_FUNCTION_FUNCTION_OFFSET == 16);
const _: () = assert!(REALIZED_FUNCTION_TYPE_ARGS_OFFSET == 24);

pub const HOST_CLOSURE_HEADER_OFFSET: usize = offset_of!(HostClosureObject, header);
pub const HOST_CLOSURE_LAYOUT_OFFSET: usize = offset_of!(HostClosureObject, layout);
pub const HOST_CLOSURE_ENTRY_OFFSET: usize = offset_of!(HostClosureObject, entry);

const _: () = assert!(HOST_CLOSURE_HEADER_OFFSET == 0);
const _: () = assert!(HOST_CLOSURE_LAYOUT_OFFSET == 2);
const _: () = assert!(HOST_CLOSURE_ENTRY_OFFSET == CALLABLE_ENTRY_OFFSET);
