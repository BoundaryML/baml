use core::mem::{offset_of, size_of};

use baml_type::FunctionParamMode;
use bex2_heap_types::{
    AbiMutPtr, AbiPtr, ClassObject, EnumObject, EnumVariantObject, InterfaceObject, LangPackage,
    PackageKind, RawFunctionObject, StringObject, ThinPtr, TypeObject,
};
use borsh::{BorshDeserialize, BorshSerialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum StaticPackageKind {
    Language(StaticLangPackage),
    #[default]
    Ordinary,
}

macro_rules! static_lang_package {
    ($($variant:ident),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
        pub enum StaticLangPackage {
            $($variant,)*
        }

        impl From<LangPackage> for StaticLangPackage {
            fn from(value: LangPackage) -> Self {
                match value {
                    $(LangPackage::$variant => Self::$variant,)*
                }
            }
        }

        impl From<StaticLangPackage> for LangPackage {
            fn from(value: StaticLangPackage) -> Self {
                match value {
                    $(StaticLangPackage::$variant => Self::$variant,)*
                }
            }
        }
    };
}

static_lang_package!(
    Baml, Reflect, Ai, Log, Trace, Testing, Assert, Openai, Anthropic, Typesafeai, Google, Aws,
    Vercel, ClaudeCode, Codex, Sap, Ast,
);

impl From<PackageKind> for StaticPackageKind {
    fn from(value: PackageKind) -> Self {
        match value {
            PackageKind::Language(lang) => Self::Language(lang.into()),
            PackageKind::Ordinary => Self::Ordinary,
        }
    }
}

impl From<StaticPackageKind> for PackageKind {
    fn from(value: StaticPackageKind) -> Self {
        match value {
            StaticPackageKind::Language(lang) => Self::Language(lang.into()),
            StaticPackageKind::Ordinary => Self::Ordinary,
        }
    }
}

pub const STATIC_WELL_KNOWN_NONE: u32 = u32::MAX;

macro_rules! well_known_classes {
    ($($variant:ident = $disc:literal => ($ns:literal, $name:literal), [$($field:literal),*];)*) => {
        #[repr(u8)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum WellKnownClass {
            $($variant = $disc,)*
        }

        impl WellKnownClass {
            pub const ALL: [Self; Self::COUNT] = [$(Self::$variant,)*];

            pub const fn baml_path(self) -> (&'static str, &'static str) {
                match self {
                    $(Self::$variant => ($ns, $name),)*
                }
            }

            pub const fn field_names(self) -> &'static [&'static str] {
                match self {
                    $(Self::$variant => &[$($field),*],)*
                }
            }
        }
    };
}

well_known_classes! {
    DivisionByZero = 0 => ("panics", "DivisionByZero"), ["dividend"];
    IndexOutOfBounds = 1 => ("panics", "IndexOutOfBounds"), ["index", "length"];
    InvalidFieldAccess = 2 => ("panics", "InvalidFieldAccess"), ["field_index", "field_count"];
    MapKeyNotFound = 3 => ("panics", "MapKeyNotFound"), ["key"];
    StackOverflow = 4 => ("panics", "StackOverflow"), ["message"];
    AssertionFailed = 5 => ("panics", "AssertionFailed"), ["message"];
    Unreachable = 6 => ("panics", "Unreachable"), ["message"];
    Cancelled = 7 => ("panics", "Cancelled"), ["message"];
    UserPanic = 8 => ("panics", "UserPanic"), ["message"];
    Exit = 9 => ("panics", "Exit"), ["code"];
    AllocFailure = 10 => ("panics", "AllocFailure"), ["message"];
    HostUnavailable = 11 => ("panics", "HostUnavailable"), ["resource", "message"];
    NegativeBitShift = 12 => ("panics", "NegativeBitShift"), ["message"];
    SdkPanic = 13 => ("panics", "SdkPanic"), ["message"];
    HostContractViolation = 14 => ("panics", "HostContractViolation"),
        ["message", "class_name", "language"];
    Todo = 15 => ("panics", "Todo"), ["message"];
    ReentrantLock = 16 => ("panics", "ReentrantLock"), ["message"];
    Deadlock = 17 => ("panics", "Deadlock"), ["message"];
    InvalidArgument = 18 => ("errors", "InvalidArgument"), ["message"];
    ErrorContext = 19 => ("errors", "Context"), ["error", "stack_trace", "cause"];
    StackTrace = 20 => ("errors", "StackTrace"), ["frames"];
    StackFrame = 21 => ("errors", "StackFrame"), ["file", "line", "function_name"];
    JsonParseError = 22 => ("json", "ParseError"), ["message"];
    JsonDecodeError = 23 => ("json", "DecodeError"), ["message", "path"];
    JsonSerializationError = 24 => ("json", "SerializationError"),
        ["message", "path", "reason"];
    DefaultHasher = 25 => ("hash", "DefaultHasher"), [];
    OsThread = 26 => ("sys", "OsThread"), [];
}

impl WellKnownClass {
    pub const COUNT: usize = 27;

    pub const CORE_PANIC_AND_ERROR: &'static [Self] = Self::ALL.split_at(22).0;

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn is_panic(self) -> bool {
        (self as u8) < 18
    }

    #[inline]
    pub const fn is_rust(self) -> bool {
        matches!(self, Self::DefaultHasher | Self::OsThread)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticWellKnown {
    pub classes: [u32; WellKnownClass::COUNT],
    pub ordering_enum: Option<u32>,
}

impl Default for StaticWellKnown {
    fn default() -> Self {
        Self {
            classes: [STATIC_WELL_KNOWN_NONE; WellKnownClass::COUNT],
            ordering_enum: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticProgramMetadata {
    pub root_package_idx: u32,
    pub packages: Vec<StaticPackageDesc>,
    pub classes: Vec<StaticClassDesc>,
    pub enums: Vec<StaticEnumDesc>,
    pub interfaces: Vec<StaticInterfaceDesc>,
    pub type_aliases: Vec<StaticTypeAliasDesc>,
    pub types: Vec<StaticTypeDesc>,
    pub functions: Vec<StaticFuncDesc>,
    pub globals: Vec<StaticGlobalDesc>,
    pub strings: Vec<String>,
    pub well_known: StaticWellKnown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticLinkKeys {
    pub packages: Vec<u32>,
    /// Runtime ids of the packages this module defines. Every other package
    /// must already be registered when the module loads.
    pub defines: Vec<u32>,
    /// Per [`StaticProgramMetadata::functions`] entry: for a top-level
    /// function, its runtime package id and its index among the functions of
    /// that package; `None` for class hook adapters and lambdas, which are
    /// never shared.
    pub functions: Vec<Option<(u32, u32)>>,
    pub impl_rules: Vec<Vec<(u32, u32)>>,
    pub type_index_base: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticPackageDesc {
    pub kind: StaticPackageKind,
    pub name: String,
    pub version: String,
    pub edges: Vec<(String, u32)>,
    pub surface: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticTypeAliasDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace_path: Option<String>,
    pub type_tag: u64,
    pub def_ty_idx: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticGlobalDesc {
    pub pkg_idx: u32,
    pub namespace_path: Option<String>,
    pub name: String,
    pub slot: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticTagDesc {
    pub tag_class_idx: u32,
    pub build_func_idx: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticClassDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace_path: Option<String>,
    pub docstring: Option<String>,
    pub type_tag: u64,
    pub type_args: u16,
    pub is_rust: bool,
    pub is_panic: bool,
    pub fields: Vec<StaticFieldDesc>,
    pub methods: Vec<(String, u32)>,
    pub drop_hook: Option<u32>,
    pub tags: Vec<StaticTagDesc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct StaticFieldDesc {
    pub name: String,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub json_rename: Option<String>,
    pub skip: bool,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub json_omit_null: bool,
    pub ty_idx: u32,
    pub tags: Vec<StaticTagDesc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticEnumDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace_path: Option<String>,
    pub docstring: Option<String>,
    pub type_tag: u64,
    pub variants: Vec<StaticEnumVariantDesc>,
    pub tags: Vec<StaticTagDesc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticEnumVariantDesc {
    pub index: u32,
    pub name: String,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub json_rename: Option<String>,
    pub skip: bool,
    pub tags: Vec<StaticTagDesc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticInterfaceDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace_path: Option<String>,
    pub type_tag: u64,
    pub type_args: u16,
    pub field_count: u16,
    pub assoc_count: u16,
    pub assoc_names: Vec<String>,
    /// Declared direct super-interface requirements (`interface A requires B<...>`).
    /// Type parameter refs `0..type_args` refer to this interface's generic params;
    /// `type_args..type_args + assoc_count` refer to `Self.<Assoc>` pins.
    pub requires: Vec<StaticInterfaceBoundDesc>,
    pub is_tuple_compare: bool,
    pub default_impl_fn_indices: Option<Vec<Option<u32>>>,
    pub method_names: Vec<String>,
    pub default_fn_indices: Vec<Option<u32>>,
    pub impl_rules: Vec<StaticImplRuleDesc>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticInterfaceBoundDesc {
    pub iface_idx: u32,
    pub args_ty_indices: Vec<u32>,
    pub assoc_bindings: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticImplRuleDesc {
    pub owner_pkg_idx: u32,
    pub for_ty_idx: u32,
    pub generic_param_bounds: Vec<Vec<StaticInterfaceBoundDesc>>,
    pub interface_args_ty_indices: Vec<u32>,
    pub interface_assoc: Vec<(u32, u32)>,
    pub method_fn_indices: Vec<Option<u32>>,
    pub method_frames: Vec<Vec<u32>>,
    pub field_links: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticFnParamTypeDesc {
    pub name: Option<String>,
    pub ty_idx: u32,
    pub mode: FunctionParamMode,
    pub ownership: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum StaticTypeDesc {
    Null,
    Bool,
    Int,
    Float,
    String,
    Bytes,
    BigInt,
    Class(u32, Vec<u32>),
    Enum(u32),
    EnumVariant(u32, String),
    Interface(u32, Vec<u32>, Vec<(String, u32)>),
    TypeAlias(u32),
    Array(u32),
    Map(u32, u32),
    Tuple(Vec<u32>),
    Optional(u32),
    Union(Vec<u32>),
    LiteralInt(i64),
    LiteralBool(bool),
    LiteralString(String),
    LiteralFloat(u64),
    LiteralBigInt(String),
    Function {
        kind: u8,
        params: Vec<StaticFnParamTypeDesc>,
        ret: u32,
        throws: u32,
        has_lends: bool,
    },
    Future(u32, u32),
    Resource,
    PromptAst,
    Unknown,
    Never,
    Type,
    TypeArgRef(u32),
    AssociatedTypeProjection {
        base: u32,
        iface_idx: u32,
        iface_args: Vec<u32>,
        iface_assoc: Vec<(String, u32)>,
        member: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticParamDesc {
    pub name: String,
    pub is_kwarg: bool,
    pub ownership: u8,
    pub ty_idx: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StaticFuncDesc {
    pub pkg_idx: u32,
    pub name: String,
    pub namespace: Option<String>,
    pub docstring: Option<String>,
    pub entry_fn_ptr_idx: u32,
    pub type_arg_count: u32,
    pub capture_count: u32,
    pub body_required_type_args: u16,
    /// `true` iff this is a top-level free function exported by its owning
    /// package (inserted into `PackageObject::free_functions`).
    pub is_free_export: bool,
    /// `true` iff this is a `macro function` (`RawFunctionObject::is_macro`).
    pub is_macro: bool,
    /// Callable capability (`0 = Shared`, `1 = Mut`, `2 = Once`).
    pub closure_kind: u8,
    /// `true` iff this function has a `lends` clause.
    pub has_lends: bool,
    /// Value parameters (`RawFunctionObject::value_args`).
    pub params: Vec<StaticParamDesc>,
    pub ret_ty_idx: Option<u32>,
    pub throws_ty_idx: Option<u32>,
    /// Typed `@` tags attached to the declaration, in declaration order.
    pub tags: Vec<StaticTagDesc>,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[expect(clippy::pub_underscore_fields)]
pub struct ExportTypePatch {
    pub target_slot: AbiMutPtr<AbiPtr<TypeObject>>,
    pub type_idx: u32,
    pub _pad: u32,
}

// SAFETY: patch records live in read-only static metadata and are applied once at startup.
unsafe impl Sync for ExportTypePatch {}

/// Writable `.bss` descriptor emitted by Cranelift under
/// [`crate::STATIC_TABLES_SYMBOL`] and populated once at startup by
/// `bex2_runtime::static_materialize::materialize_static_metadata`.
///
/// Every pointer is an 8-byte [`AbiPtr`] / [`AbiMutPtr`] and every count a `u64`,
/// and the arrays the pointers address have 8-byte elements, so the code generator
/// lays out the table and its arrays the same way for wasm32 and 64-bit targets.
#[repr(C)]
pub struct StaticRuntimeTables {
    pub classes_ptr: AbiMutPtr<Option<ThinPtr<ClassObject>>>,
    pub class_count: u64,
    pub enums_ptr: AbiMutPtr<Option<ThinPtr<EnumObject>>>,
    pub enum_count: u64,
    pub variants_ptr: AbiMutPtr<AbiPtr<EnumVariantObject>>,
    pub variant_count: u64,
    pub interfaces_ptr: AbiMutPtr<Option<ThinPtr<InterfaceObject>>>,
    pub interface_count: u64,
    pub types_ptr: AbiMutPtr<AbiPtr<TypeObject>>,
    pub type_count: u64,
    pub funcs_ptr: AbiMutPtr<AbiPtr<RawFunctionObject>>,
    pub func_count: u64,
    pub strings_ptr: AbiMutPtr<AbiPtr<StringObject>>,
    pub string_count: u64,
    pub export_type_patches_ptr: AbiPtr<ExportTypePatch>,
    pub export_type_patch_count: u64,
    pub class_symbol_slots_ptr: AbiPtr<AbiMutPtr<AbiPtr<u8>>>,
    pub enum_symbol_slots_ptr: AbiPtr<AbiMutPtr<AbiPtr<u8>>>,
}

const _: () = assert!(size_of::<Option<ThinPtr<ClassObject>>>() == 8);
const _: () = assert!(size_of::<Option<ThinPtr<EnumObject>>>() == 8);
const _: () = assert!(size_of::<AbiPtr<EnumVariantObject>>() == 8);
const _: () = assert!(size_of::<Option<ThinPtr<InterfaceObject>>>() == 8);
const _: () = assert!(size_of::<AbiPtr<TypeObject>>() == 8);
const _: () = assert!(size_of::<AbiPtr<RawFunctionObject>>() == 8);
const _: () = assert!(size_of::<AbiPtr<StringObject>>() == 8);

// SAFETY: written once during single-threaded program startup initialization, read-only afterwards.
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
pub const STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET: usize =
    offset_of!(StaticRuntimeTables, class_symbol_slots_ptr);
pub const STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET: usize =
    offset_of!(StaticRuntimeTables, enum_symbol_slots_ptr);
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
const _: () = assert!(STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET == 128);
const _: () = assert!(STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET == 136);
const _: () = assert!(STATIC_TABLES_SIZE == 144);
