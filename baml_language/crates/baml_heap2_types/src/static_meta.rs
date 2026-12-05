//! Borsh-serialized static program metadata emitted by Cranelift and the
//! writable runtime pointer tables populated once at program startup.

use core::mem::{offset_of, size_of};

use borsh::{BorshDeserialize, BorshSerialize};

use crate::{
    ClassObject, EnumObject, EnumVariantObject, InterfaceObject, PackageKind, RawFunctionObject,
    StringObject, ThinPtr, TypeObject,
};

/// Complete static program metadata serialized with Borsh by Cranelift under
/// [`crate::STATIC_META_SYMBOL`] and materialized into a `'static`
/// [`crate::PackageArena`] at program startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticProgramMetadata {
    pub packages: Vec<StaticPackageDesc>,
    pub classes: Vec<StaticClassDesc>,
    pub enums: Vec<StaticEnumDesc>,
    pub interfaces: Vec<StaticInterfaceDesc>,
    pub types: Vec<StaticTypeDesc>,
    pub functions: Vec<StaticFuncDesc>,
    /// Long strings (> 29 bytes) materialized as [`StringObject`]s.
    pub strings: Vec<String>,
}

/// Static descriptor for a [`crate::PackageObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticPackageDesc {
    pub kind: PackageKind,
    pub name: String,
    pub version: String,
}

/// Optional compiled C-ABI hook indices into [`crate::STATIC_FN_PTRS_SYMBOL`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticClassHooks {
    pub from_json: Option<u32>,
    pub to_json: Option<u32>,
    pub eq: Option<u32>,
    pub to_string: Option<u32>,
    pub cleanup: Option<u32>,
}

/// Static descriptor for a [`ClassObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticClassDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace_path: Option<String>,
    pub type_tag: u64,
    pub type_args: u16,
    pub is_rust: bool,
    pub is_panic: bool,
    pub fields: Vec<StaticFieldDesc>,
    pub hooks: StaticClassHooks,
}

/// Static descriptor for a [`crate::ClassField`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticFieldDesc {
    pub name: String,
    pub alias: Option<String>,
    pub json_rename: Option<String>,
    pub skip: bool,
    pub json_omit_null: bool,
    pub ty_idx: u32,
}

/// Static descriptor for an [`EnumObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticEnumDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace_path: Option<String>,
    pub type_tag: u64,
    pub variants: Vec<StaticEnumVariantDesc>,
}

/// Static descriptor for an [`EnumVariantObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticEnumVariantDesc {
    pub index: u32,
    pub name: String,
    pub alias: Option<String>,
    pub json_rename: Option<String>,
    pub skip: bool,
}

/// Static descriptor for an [`InterfaceObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticInterfaceDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace_path: Option<String>,
    pub type_tag: u64,
    pub type_args: u16,
    pub method_names: Vec<String>,
    /// Per-method default function index into [`StaticProgramMetadata::functions`].
    pub default_fn_indices: Vec<Option<u32>>,
    pub impl_rules: Vec<StaticImplRuleDesc>,
}

/// Static descriptor for an [`crate::ImplRuleObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticImplRuleDesc {
    pub owner_pkg_idx: u32,
    /// Index into [`StaticProgramMetadata::types`] for `for_ty_pattern`.
    pub for_ty_idx: u32,
    /// Indices into [`StaticProgramMetadata::types`] for `interface_args`.
    pub interface_args_ty_indices: Vec<u32>,
    /// Per interface method index: optional index into [`StaticProgramMetadata::functions`].
    pub method_fn_indices: Vec<Option<u32>>,
    /// Per interface field index: slot index on the implementor instance.
    pub field_links: Vec<u32>,
}

/// Static descriptor for a [`TypeObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum StaticTypeDesc {
    Null,
    Bool,
    Int,
    Float,
    String,
    Bytes,
    BigInt,
    /// `(class_idx, type_arg_ty_indices)`
    Class(u32, Vec<u32>),
    /// `enum_idx`
    Enum(u32),
    /// `(interface_idx, type_arg_ty_indices)`
    Interface(u32, Vec<u32>),
    /// `elem_ty_idx`
    Array(u32),
    /// `(key_ty_idx, value_ty_idx)`
    Map(u32, u32),
    /// `elem_ty_indices`
    Tuple(Vec<u32>),
    /// `inner_ty_idx`
    Optional(u32),
    /// `member_ty_indices`
    Union(Vec<u32>),
    LiteralInt(i64),
    LiteralBool(bool),
    LiteralString(String),
    /// IEEE-754 bit representation (`f64::to_bits()`).
    LiteralFloat(u64),
    Function,
    Future,
    Unknown,
    Never,
    Type,
}

/// Static descriptor for a [`RawFunctionObject`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticFuncDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace: Option<String>,
    /// Index into the compiled function pointer table (`__baml_static_fn_ptrs`).
    pub entry_fn_ptr_idx: u32,
    pub capture_count: u32,
}

/// Relocates a `*const TypeObject` field inside a writable [`crate::ExportTable`]
/// entry once static metadata is materialized.
#[repr(C)]
#[derive(Clone, Copy)]
#[expect(clippy::pub_underscore_fields)]
pub struct ExportTypePatch {
    pub target_slot: *mut *const TypeObject,
    pub type_idx: u32,
    pub _pad: u32,
}

// SAFETY: patch records live in read-only static metadata and are applied once at startup.
#[expect(unsafe_code)]
unsafe impl Sync for ExportTypePatch {}

/// Writable `.bss` descriptor emitted by Cranelift under
/// [`crate::STATIC_TABLES_SYMBOL`] and populated once at startup by
/// `baml_heap2::materialize_static_metadata`.
///
/// DST object tables (`classes`, `enums`, `interfaces`) store 8-byte
/// `Option<ThinPtr<T>>` slots (null in `.bss` before startup) rather than
/// 16-byte Rust fat pointers so compiled code loads every entry with a single
/// 64-bit load.
#[repr(C)]
pub struct StaticRuntimeTables {
    pub classes_ptr: *mut Option<ThinPtr<ClassObject>>,
    pub class_count: usize,
    pub enums_ptr: *mut Option<ThinPtr<EnumObject>>,
    pub enum_count: usize,
    pub variants_ptr: *mut *const EnumVariantObject,
    pub variant_count: usize,
    pub interfaces_ptr: *mut Option<ThinPtr<InterfaceObject>>,
    pub interface_count: usize,
    pub types_ptr: *mut *const TypeObject,
    pub type_count: usize,
    pub funcs_ptr: *mut *const RawFunctionObject,
    pub func_count: usize,
    pub strings_ptr: *mut *const StringObject,
    pub string_count: usize,
    pub export_type_patches_ptr: *const ExportTypePatch,
    pub export_type_patch_count: usize,
}

const _: () = assert!(size_of::<Option<ThinPtr<ClassObject>>>() == 8);
const _: () = assert!(size_of::<Option<ThinPtr<EnumObject>>>() == 8);
const _: () = assert!(size_of::<*const EnumVariantObject>() == 8);
const _: () = assert!(size_of::<Option<ThinPtr<InterfaceObject>>>() == 8);
const _: () = assert!(size_of::<*const TypeObject>() == 8);
const _: () = assert!(size_of::<*const RawFunctionObject>() == 8);
const _: () = assert!(size_of::<*const StringObject>() == 8);

// SAFETY: written once during single-threaded program startup initialization, read-only afterwards.
#[expect(unsafe_code)]
unsafe impl Sync for StaticRuntimeTables {}

pub const EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET: usize = offset_of!(ExportTypePatch, target_slot);
pub const EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET: usize = offset_of!(ExportTypePatch, type_idx);
pub const EXPORT_TYPE_PATCH_SIZE: usize = size_of::<ExportTypePatch>();

const _: () = assert!(EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET == 0);
const _: () = assert!(EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET == 8);
const _: () = assert!(EXPORT_TYPE_PATCH_SIZE == 16);

pub const STATIC_TABLES_CLASSES_PTR_OFFSET: usize = offset_of!(StaticRuntimeTables, classes_ptr);
pub const STATIC_TABLES_CLASS_COUNT_OFFSET: usize = offset_of!(StaticRuntimeTables, class_count);
pub const STATIC_TABLES_ENUMS_PTR_OFFSET: usize = offset_of!(StaticRuntimeTables, enums_ptr);
pub const STATIC_TABLES_ENUM_COUNT_OFFSET: usize = offset_of!(StaticRuntimeTables, enum_count);
pub const STATIC_TABLES_VARIANTS_PTR_OFFSET: usize = offset_of!(StaticRuntimeTables, variants_ptr);
pub const STATIC_TABLES_VARIANT_COUNT_OFFSET: usize =
    offset_of!(StaticRuntimeTables, variant_count);
pub const STATIC_TABLES_INTERFACES_PTR_OFFSET: usize =
    offset_of!(StaticRuntimeTables, interfaces_ptr);
pub const STATIC_TABLES_INTERFACE_COUNT_OFFSET: usize =
    offset_of!(StaticRuntimeTables, interface_count);
pub const STATIC_TABLES_TYPES_PTR_OFFSET: usize = offset_of!(StaticRuntimeTables, types_ptr);
pub const STATIC_TABLES_TYPE_COUNT_OFFSET: usize = offset_of!(StaticRuntimeTables, type_count);
pub const STATIC_TABLES_FUNCS_PTR_OFFSET: usize = offset_of!(StaticRuntimeTables, funcs_ptr);
pub const STATIC_TABLES_FUNC_COUNT_OFFSET: usize = offset_of!(StaticRuntimeTables, func_count);
pub const STATIC_TABLES_STRINGS_PTR_OFFSET: usize = offset_of!(StaticRuntimeTables, strings_ptr);
pub const STATIC_TABLES_STRING_COUNT_OFFSET: usize = offset_of!(StaticRuntimeTables, string_count);
pub const STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET: usize =
    offset_of!(StaticRuntimeTables, export_type_patches_ptr);
pub const STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET: usize =
    offset_of!(StaticRuntimeTables, export_type_patch_count);
pub const STATIC_TABLES_SIZE: usize = size_of::<StaticRuntimeTables>();

const _: () = assert!(STATIC_TABLES_CLASSES_PTR_OFFSET == 0);
const _: () = assert!(STATIC_TABLES_CLASS_COUNT_OFFSET == 8);
const _: () = assert!(STATIC_TABLES_ENUMS_PTR_OFFSET == 16);
const _: () = assert!(STATIC_TABLES_ENUM_COUNT_OFFSET == 24);
const _: () = assert!(STATIC_TABLES_VARIANTS_PTR_OFFSET == 32);
const _: () = assert!(STATIC_TABLES_VARIANT_COUNT_OFFSET == 40);
const _: () = assert!(STATIC_TABLES_INTERFACES_PTR_OFFSET == 48);
const _: () = assert!(STATIC_TABLES_INTERFACE_COUNT_OFFSET == 56);
const _: () = assert!(STATIC_TABLES_TYPES_PTR_OFFSET == 64);
const _: () = assert!(STATIC_TABLES_TYPE_COUNT_OFFSET == 72);
const _: () = assert!(STATIC_TABLES_FUNCS_PTR_OFFSET == 80);
const _: () = assert!(STATIC_TABLES_FUNC_COUNT_OFFSET == 88);
const _: () = assert!(STATIC_TABLES_STRINGS_PTR_OFFSET == 96);
const _: () = assert!(STATIC_TABLES_STRING_COUNT_OFFSET == 104);
const _: () = assert!(STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET == 112);
const _: () = assert!(STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET == 120);
const _: () = assert!(STATIC_TABLES_SIZE == 128);
