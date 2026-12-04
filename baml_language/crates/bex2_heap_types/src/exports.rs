//! Uniform C-ABI export table, `baml pack` dispatch table, and unwind table ABI.
//!
//! Cranelift emits these read-only tables into the compiled object file under
//! the fixed symbol names declared below. `bex2_runtime`'s CLI entry and host
//! loaders read them directly without knowing anything about the compiler.

use core::{
    ffi::c_void,
    mem::{offset_of, size_of},
};

use crate::{
    object::{ClassObject, TypeObject},
    value::Value,
};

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

/// Exported symbol name for the [`ExportExt`] descriptor (library hosts only;
/// executables ignore it).
pub const EXPORT_EXT_SYMBOL: &str = "baml_export_ext";

/// Current version written into [`ExportExt::version`].
pub const EXPORT_EXT_VERSION: u32 = 1;

/// [`ExportedFuncExt::flags`]: the function may park its task (sleep, await,
/// spawn, I/O, or an indirect call). It cannot run where tasks cannot switch.
pub const EXPORT_FLAG_MAY_WAIT: u32 = 1;

/// [`ExportedFuncExt::flags`]: the function is a method; `self` is its first parameter.
pub const EXPORT_FLAG_METHOD: u32 = 2;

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
    unsafe extern "C" fn(worker: *mut c_void, args: *const Value, argc: usize, out: *mut Value);

/// Program global initialization routine called once before invoking user entrypoints.
pub type ProgramInitFn = unsafe extern "C" fn(worker: *mut c_void);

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

/// Extra facts about one exported function, parallel to [`ExportTable::funcs_ptr`].
#[repr(C)]
pub struct ExportedFuncExt {
    /// Name with its namespace (`ns.func`, `Class.method`).
    pub qualified_name_ptr: *const u8,
    pub qualified_name_len: usize,
    /// Declared throws type (null when it has no type object).
    pub throws_ty: *const TypeObject,
    /// Class of a method (`EXPORT_FLAG_METHOD`), else null.
    pub self_class: *const ClassObject,
    /// Number of type parameters of a generic function.
    pub type_param_count: u32,
    /// `EXPORT_FLAG_*` bits.
    pub flags: u32,
    /// One [`TYPE_PARAM_MARK_NONE`] / [`TYPE_PARAM_MARK_NESTED`] / type
    /// parameter index per parameter (`param_count` entries; null when none).
    pub param_marks_ptr: *const u32,
    /// The same mark for the return type.
    pub return_mark: u32,
    pub _pad: u32,
    /// Per parameter, a hash of its exact declared type (`param_count`
    /// entries; equal hashes mean the same declared type within one build).
    pub param_type_hashes_ptr: *const u64,
    /// The same hash for the return type.
    pub return_type_hash: u64,
    /// Per parameter whose declared type is a function type, its signature
    /// (`param_count` entries, null otherwise).
    pub param_sigs_ptr: *const *const FnSig,
    /// The signature of a function-typed return value, or null.
    pub return_sig: *const FnSig,
    /// Per parameter, a hash of its default expression's source text, 0
    /// without a default (`param_count` entries; null when none has one).
    pub param_default_digests_ptr: *const u64,
}

unsafe impl Sync for ExportedFuncExt {}

/// The declared signature of a function type, for checking values that cross
/// a library boundary (function values carry no signature at run time).
#[repr(C)]
pub struct FnSig {
    /// Parameter types (`param_count` entries; an entry is null when the type has no object).
    pub params_ptr: *const *const TypeObject,
    pub param_count: usize,
    /// Return type (null when it has no object).
    pub ret: *const TypeObject,
    /// Declared throws type (null when it has no object). Part of the
    /// function type's identity: compiled code reads a caught value as this
    /// type (a catch-all arm does not check it).
    pub throws: *const TypeObject,
    /// 1 when every type above is exact: no type parameter, function, future,
    /// recursive alias or other erased type, and every type has an object.
    pub checked: u32,
    pub _pad: u32,
    /// Hash of the function type with its throws type left out (0 when it
    /// mentions a type parameter): where a parameter's function type declares
    /// no throws (`unknown` at run time), a function value of any throws type
    /// with this hash is accepted.
    pub loose_hash: u64,
}

unsafe impl Sync for FnSig {}

pub const FN_SIG_PARAMS_PTR_OFFSET: usize = offset_of!(FnSig, params_ptr);
pub const FN_SIG_PARAM_COUNT_OFFSET: usize = offset_of!(FnSig, param_count);
pub const FN_SIG_RET_OFFSET: usize = offset_of!(FnSig, ret);
pub const FN_SIG_THROWS_OFFSET: usize = offset_of!(FnSig, throws);
pub const FN_SIG_LOOSE_HASH_OFFSET: usize = offset_of!(FnSig, loose_hash);
pub const FN_SIG_CHECKED_OFFSET: usize = offset_of!(FnSig, checked);
pub const FN_SIG_SIZE: usize = size_of::<FnSig>();
const _: () = assert!(FN_SIG_SIZE == 48);

/// Type-parameter mark: the type does not mention a type parameter.
pub const TYPE_PARAM_MARK_NONE: u32 = u32::MAX;
/// Type-parameter mark: the type mentions a type parameter inside (`T[]`, `map<string, T>`).
pub const TYPE_PARAM_MARK_NESTED: u32 = u32::MAX - 1;

/// A trampoline that a function value can point at, with its arity.
#[repr(C)]
pub struct ExportedCallable {
    /// The trampoline address (`ClosureObject::fn_ptr`, `RawFunctionObject::fn_ptr`, ...).
    pub fn_ptr: *const u8,
    /// Parameters the trampoline expects after the closure (for a closure) or
    /// including the receiver (for a method).
    pub arity: u32,
    /// `CALLABLE_FLAG_*` bits.
    pub flags: u32,
}

unsafe impl Sync for ExportedCallable {}

/// [`ExportedCallable::flags`]: a closure trampoline; `args[0]` is the closure.
pub const CALLABLE_FLAG_CLOSURE: u32 = 1;
/// [`ExportedCallable::flags`]: the function may park its task.
pub const CALLABLE_FLAG_MAY_WAIT: u32 = 2;

/// The qualified name (`package.namespace.Name`) of an emitted class or enum.
#[repr(C)]
pub struct ExportedClassName {
    pub class: *const ClassObject,
    pub name_ptr: *const u8,
    pub name_len: usize,
}

unsafe impl Sync for ExportedClassName {}

/// Library-host extension of the export table, emitted under [`EXPORT_EXT_SYMBOL`].
#[repr(C)]
pub struct ExportExt {
    pub version: u32,
    pub _pad: u32,
    /// One entry per exported function, in [`ExportTable::funcs_ptr`] order.
    pub funcs_ptr: *const ExportedFuncExt,
    pub func_count: usize,
    /// Every emitted class and enum with its qualified name.
    pub classes_ptr: *const ExportedClassName,
    pub class_count: usize,
    /// The class hook that can wait, when one does (UTF-8, not terminated;
    /// null when none): it marks every function as able to wait.
    pub wait_hook_ptr: *const u8,
    pub wait_hook_len: usize,
    /// Every trampoline a function value can point at.
    pub callables_ptr: *const ExportedCallable,
    pub callable_count: usize,
}

unsafe impl Sync for ExportExt {}

pub const EXPORTED_FUNC_EXT_NAME_PTR_OFFSET: usize =
    offset_of!(ExportedFuncExt, qualified_name_ptr);
pub const EXPORTED_FUNC_EXT_NAME_LEN_OFFSET: usize =
    offset_of!(ExportedFuncExt, qualified_name_len);
pub const EXPORTED_FUNC_EXT_THROWS_OFFSET: usize = offset_of!(ExportedFuncExt, throws_ty);
pub const EXPORTED_FUNC_EXT_SELF_CLASS_OFFSET: usize = offset_of!(ExportedFuncExt, self_class);
pub const EXPORTED_FUNC_EXT_TYPE_PARAMS_OFFSET: usize =
    offset_of!(ExportedFuncExt, type_param_count);
pub const EXPORTED_FUNC_EXT_FLAGS_OFFSET: usize = offset_of!(ExportedFuncExt, flags);
pub const EXPORTED_FUNC_EXT_PARAM_MARKS_OFFSET: usize =
    offset_of!(ExportedFuncExt, param_marks_ptr);
pub const EXPORTED_FUNC_EXT_RETURN_MARK_OFFSET: usize = offset_of!(ExportedFuncExt, return_mark);
pub const EXPORTED_FUNC_EXT_PARAM_HASHES_OFFSET: usize =
    offset_of!(ExportedFuncExt, param_type_hashes_ptr);
pub const EXPORTED_FUNC_EXT_RETURN_HASH_OFFSET: usize =
    offset_of!(ExportedFuncExt, return_type_hash);
pub const EXPORTED_FUNC_EXT_PARAM_SIGS_OFFSET: usize = offset_of!(ExportedFuncExt, param_sigs_ptr);
pub const EXPORTED_FUNC_EXT_RETURN_SIG_OFFSET: usize = offset_of!(ExportedFuncExt, return_sig);
pub const EXPORTED_FUNC_EXT_PARAM_DEFAULTS_OFFSET: usize =
    offset_of!(ExportedFuncExt, param_default_digests_ptr);
pub const EXPORTED_CALLABLE_FN_PTR_OFFSET: usize = offset_of!(ExportedCallable, fn_ptr);
pub const EXPORTED_CALLABLE_ARITY_OFFSET: usize = offset_of!(ExportedCallable, arity);
pub const EXPORTED_CALLABLE_FLAGS_OFFSET: usize = offset_of!(ExportedCallable, flags);
pub const EXPORTED_CALLABLE_SIZE: usize = size_of::<ExportedCallable>();
pub const EXPORT_EXT_CALLABLES_PTR_OFFSET: usize = offset_of!(ExportExt, callables_ptr);
pub const EXPORT_EXT_CALLABLE_COUNT_OFFSET: usize = offset_of!(ExportExt, callable_count);
pub const EXPORTED_FUNC_EXT_SIZE: usize = size_of::<ExportedFuncExt>();
pub const EXPORTED_CLASS_NAME_CLASS_OFFSET: usize = offset_of!(ExportedClassName, class);
pub const EXPORTED_CLASS_NAME_PTR_OFFSET: usize = offset_of!(ExportedClassName, name_ptr);
pub const EXPORTED_CLASS_NAME_LEN_OFFSET: usize = offset_of!(ExportedClassName, name_len);
pub const EXPORTED_CLASS_NAME_SIZE: usize = size_of::<ExportedClassName>();
pub const EXPORT_EXT_VERSION_OFFSET: usize = offset_of!(ExportExt, version);
pub const EXPORT_EXT_FUNCS_PTR_OFFSET: usize = offset_of!(ExportExt, funcs_ptr);
pub const EXPORT_EXT_FUNC_COUNT_OFFSET: usize = offset_of!(ExportExt, func_count);
pub const EXPORT_EXT_CLASSES_PTR_OFFSET: usize = offset_of!(ExportExt, classes_ptr);
pub const EXPORT_EXT_CLASS_COUNT_OFFSET: usize = offset_of!(ExportExt, class_count);
pub const EXPORT_EXT_WAIT_HOOK_PTR_OFFSET: usize = offset_of!(ExportExt, wait_hook_ptr);
pub const EXPORT_EXT_WAIT_HOOK_LEN_OFFSET: usize = offset_of!(ExportExt, wait_hook_len);
pub const EXPORT_EXT_SIZE: usize = size_of::<ExportExt>();

const _: () = assert!(EXPORTED_FUNC_EXT_SIZE == 96);
const _: () = assert!(EXPORTED_CLASS_NAME_SIZE == 24);
const _: () = assert!(EXPORTED_CALLABLE_SIZE == 16);
const _: () = assert!(EXPORT_EXT_SIZE == 72);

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
