//! C-ABI runtime structures, pinned `OSWorkerHeader` / `AnchorSegment` layouts,
//! export tables, `baml pack` dispatch tables, and unwind tables.
//!
//! Cranelift codegen and the native runtime share these exact `#[repr(C)]`
//! layouts and symbol names.

use core::{
    ffi::c_void,
    mem::{align_of, offset_of, size_of},
};

use crate::{TypeObject, Value};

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
pub const EXPORT_TABLE_VERSION: u32 = 1;

/// `PackDispatch::mode` for library builds (no CLI entry point).
pub const PACK_MODE_LIBRARY: u32 = 0;

/// `PackDispatch::mode` for single-target packed executables (`targets[0]`).
pub const PACK_MODE_SINGLE: u32 = 1;

/// `PackDispatch::mode` for multi-subcommand packed executables (`argv[1]` selects target).
pub const PACK_MODE_SUBCOMMANDS: u32 = 2;

// ============================================================================
// Entry-Point Function Signatures
// ============================================================================

/// Uniform C-ABI out-pointer trampoline for every exported BAML function.
pub type TrampolineFn =
    unsafe extern "C" fn(worker: *mut c_void, args: *const Value, argc: usize, out: *mut Value);

/// Program global initialization routine called once before invoking user entrypoints.
pub type ProgramInitFn = unsafe extern "C" fn(worker: *mut c_void);

// ============================================================================
// AnchorSegment & OSWorkerHeader (Pinned Register ABI)
// ============================================================================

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

/// Fixed `#[repr(C, align(16))]` 160-byte ABI prefix of each `OSWorker`.
///
/// Pinned in a callee-saved register (`x21` on `aarch64`, `r15` on `x86_64`) so
/// compiled code performs inline bump allocation via offsets `0` and `8`,
/// combined stack-limit / safepoint checks via offset `16`, and exception/global
/// accesses without extra indirection.
#[repr(C, align(16))]
#[expect(clippy::pub_underscore_fields)]
pub struct OSWorkerHeader {
    /// Next free byte in this worker's private `AllocationBuffer` (offset +0).
    pub allocation_cursor: *mut u8,
    /// Exclusive end of this worker's private `AllocationBuffer` (offset +8).
    pub allocation_limit: *mut u8,
    /// Active task stack-limit threshold OR `usize::MAX` STW safepoint poison (offset +16).
    pub stack_limit: *mut u8,
    /// Head of the linked list of active C->BAML [`AnchorSegment`] frames (offset +24).
    pub anchor_head: *mut AnchorSegment,
    /// Cached base pointer to the shared `Runtime` global `Value` slots (offset +32).
    pub globals_ptr: *mut Value,
    /// Number of program global `Value` slots (offset +40).
    pub globals_len: usize,
    /// Active thrown exception value (offset +48).
    pub thrown_value: Value,
    /// Optional context / stack-trace value attached to the exception (offset +64).
    pub thrown_context: Value,
    /// Non-zero when an uncaught exception is pending (offset +80).
    pub has_exception: u64,
    /// Dense `0..N-1` worker index (offset +88).
    pub worker_id: u32,
    /// Non-zero while executing inside a synchronous C->BAML callback (offset +92).
    pub rust_depth: u32,
    /// Active `*mut BexTask` pointer, or null when on `scheduler_sp` / idle (offset +96).
    pub current_task: *mut c_void,
    /// Saved OS-thread stack pointer where Rust scheduler & GC code execute (offset +104).
    pub scheduler_sp: usize,
    /// Back-pointer to the process-wide shared `Runtime` (offset +112).
    pub runtime: *const c_void,
    /// Refill chunk size in bytes for this worker's `AllocationBuffer` (offset +120).
    pub allocation_buffer_size: usize,
    /// Atomic safepoint state (`RUNNING_BAML`/`IN_NATIVE`/`AT_SAFEPOINT`/`IDLE` | `STW_HOLD`) (offset +128).
    pub safepoint_state: u32,
    /// Per-worker scheduler / debug flags (offset +132).
    pub park_flags: u32,
    /// Per-worker optional `bex2_telemetry` producer pointer; null when telemetry is off (offset +136).
    pub telemetry_state: *mut c_void,
    /// Windows x64 TEB save area `[StackBase, StackLimit, DeallocationStack]`; null on Unix (offset +144).
    pub scheduler_teb_save: *mut c_void,
    /// Explicit padding keeping `OSWorkerHeader` 16-byte aligned at 160 bytes (offset +152).
    pub _pad: usize,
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
#[expect(unsafe_code)]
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
}

// SAFETY: export tables are immutable after startup initialization.
#[expect(unsafe_code)]
unsafe impl Sync for ExportedFunc {}

/// Descriptor for a named exported BAML type.
#[repr(C)]
pub struct ExportedType {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub ty: *const TypeObject,
}

// SAFETY: export tables are immutable after startup initialization.
#[expect(unsafe_code)]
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
#[expect(unsafe_code)]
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
#[expect(unsafe_code)]
unsafe impl Sync for ExportTable {}

/// Mapping from a CLI subcommand name to an index in [`ExportTable::funcs_ptr`].
#[repr(C)]
pub struct PackTarget {
    pub subcommand_ptr: *const u8,
    pub subcommand_len: usize,
    pub func_index: usize,
}

// SAFETY: pack dispatch tables live in read-only static memory.
#[expect(unsafe_code)]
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
#[expect(unsafe_code)]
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
#[expect(unsafe_code)]
unsafe impl Sync for UnwindTable {}

// ============================================================================
// Pinned Sizes and Field Offsets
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
pub const EXPORTED_FUNC_SIZE: usize = size_of::<ExportedFunc>();

const _: () = assert!(EXPORTED_FUNC_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_FUNC_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_FUNC_DOC_PTR_OFFSET == 16);
const _: () = assert!(EXPORTED_FUNC_DOC_LEN_OFFSET == 24);
const _: () = assert!(EXPORTED_FUNC_TRAMPOLINE_OFFSET == 32);
const _: () = assert!(EXPORTED_FUNC_PARAMS_PTR_OFFSET == 40);
const _: () = assert!(EXPORTED_FUNC_PARAM_COUNT_OFFSET == 48);
const _: () = assert!(EXPORTED_FUNC_RETURN_TY_OFFSET == 56);
const _: () = assert!(EXPORTED_FUNC_SIZE == 64);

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
