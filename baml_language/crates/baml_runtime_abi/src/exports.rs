//! Uniform C-ABI export table, `baml pack` dispatch table, and unwind table ABI.
//!
//! Cranelift emits these read-only tables into the compiled object file under
//! the fixed symbol names declared below. `baml_runtime`'s CLI entry and host
//! loaders read them directly without knowing anything about the compiler.

use core::{
    ffi::c_void,
    mem::{offset_of, size_of},
};

use crate::{object::TypeObject, value::Value};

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

/// Current ABI version written into [`ExportTable::version`].
pub const EXPORT_TABLE_VERSION: u32 = 1;

/// `PackDispatch::mode` for library builds (no CLI entry point).
pub const PACK_MODE_LIBRARY: u32 = 0;

/// `PackDispatch::mode` for single-target packed executables (`targets[0]`).
pub const PACK_MODE_SINGLE: u32 = 1;

/// `PackDispatch::mode` for multi-subcommand packed executables (`argv[1]` selects target).
pub const PACK_MODE_SUBCOMMANDS: u32 = 2;

/// Uniform C-ABI out-pointer trampoline for every exported BAML function.
pub type TrampolineFn =
    unsafe extern "C" fn(mutator: *mut c_void, args: *const Value, argc: usize, out: *mut Value);

/// Program global initialization routine called once before invoking user entrypoints.
pub type ProgramInitFn = unsafe extern "C" fn(mutator: *mut c_void);

/// Descriptor for a single parameter of an [`ExportedFunc`].
#[repr(C)]
pub struct ExportedParam {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub ty: *const TypeObject,
    /// `1` if the parameter has a default expression and accepts `Value::OMITTED`.
    pub has_default: u8,
    pub _pad: [u8; 7],
}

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

unsafe impl Sync for ExportedFunc {}

/// Descriptor for a named exported BAML type.
#[repr(C)]
pub struct ExportedType {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub ty: *const TypeObject,
}

unsafe impl Sync for ExportedType {}

/// Descriptor for a program global slot.
#[repr(C)]
pub struct ExportedGlobal {
    pub name_ptr: *const u8,
    pub name_len: usize,
    pub slot_index: usize,
    pub ty: *const TypeObject,
}

unsafe impl Sync for ExportedGlobal {}

/// Root export table emitted under [`EXPORT_TABLE_SYMBOL`].
#[repr(C)]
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

unsafe impl Sync for ExportTable {}

/// Mapping from a CLI subcommand name to an index in [`ExportTable::funcs_ptr`].
#[repr(C)]
pub struct PackTarget {
    pub subcommand_ptr: *const u8,
    pub subcommand_len: usize,
    pub func_index: usize,
}

unsafe impl Sync for PackTarget {}

/// Dispatch metadata emitted under [`PACK_DISPATCH_SYMBOL`] for packed executables.
#[repr(C)]
pub struct PackDispatch {
    /// One of [`PACK_MODE_LIBRARY`], [`PACK_MODE_SINGLE`], or [`PACK_MODE_SUBCOMMANDS`].
    pub mode: u32,
    pub _pad: u32,
    pub program_name_ptr: *const u8,
    pub program_name_len: usize,
    pub targets_ptr: *const PackTarget,
    pub target_count: usize,
}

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

unsafe impl Sync for UnwindTable {}

// ============================================================================
// Pinned sizes and field offsets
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
