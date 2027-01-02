use baml_base::{LangItem, Name, RustPayloadKind, lang_item};
use baml_type::{
    ClassCrossing, MediaKind, WireName,
    wire::{DepSlot, Dependencies, Digest},
};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{
    ids::{
        BcuFileId, BcuSpan, Func, FuncId, Global, GlobalId, GlobalRef, SymbolTable, TypeDef,
        TypeDefId, TypeDefRef,
    },
    mir::{ImplKey, ImplRule, MirFunction, RealizedTy, RuntimeInterface, RuntimeTy, TyTemplate},
};

/// A compiled BAML package (or `Session.eval` submission) in `.bcu` wire form.
///
/// Paired with `.bmeta` ([`crate::BcuMeta`]), a [`BcuModule`] carries all O0
/// MIR bodies, package-local `implements` rules, and
/// runtime declaration metadata omitted from `.bmeta` — self-contained for both
/// static linking and single-unit grafting with zero Salsa dependencies.
///
/// # Determinism
///
/// A module is always in [deterministic form](crate::deterministic), so everything
/// about it that depends on order is a function of what it holds, and not of
/// the order a compiler came to it in: its encoded bytes,
/// [`Self::payload_digest`], its ids and dependency slots, and `==`. This is
/// the only form of a `.bcu` to store, hash, sign, or compare across builds.
///
/// The form is only that: a deterministic arrangement of the stored bytes.
/// It is not canonical in the type system's sense and is not its normal
/// form. The order of a union's members, of the imports and of the
/// dependencies is arbitrary and means nothing; [`crate::deterministic`]
/// says what may and may not be read from it.
///
/// That holds by construction. The fields are [`BcuModuleTables`]'s, read
/// through `Deref`, and there is no way to write them. A module comes from
/// [`BcuModuleTables::finish`], which puts tables in that form, or from
/// bytes, which are refused if they are not in it. To change one, take
/// its tables back with [`Self::into_tables`] and finish them again.
#[derive(Debug, Clone, PartialEq, BorshSerialize)]
pub struct BcuModule(BcuModuleTables);

impl std::ops::Deref for BcuModule {
    type Target = BcuModuleTables;

    fn deref(&self) -> &BcuModuleTables {
        &self.0
    }
}

impl BcuModule {
    pub fn into_tables(self) -> BcuModuleTables {
        self.0
    }

    /// The module of tables that are in deterministic form already: the one
    /// way a module is made, from [`BcuModuleTables::finish`] and from bytes
    /// alike.
    pub(crate) fn from_arranged(tables: BcuModuleTables) -> Result<Self, NotDeterministic> {
        match tables.arrangement_fault() {
            None => Ok(Self(tables)),
            Some(fault) => Err(NotDeterministic(fault)),
        }
    }
}

/// Tables that are not a [`BcuModule`], with the rule of the
/// [deterministic form](crate::deterministic) they break.
///
/// [`BcuModuleTables::finish`] answers it for tables that have no such
/// form: their dependency table has an entry no edge leads to, or an edge
/// that leads to no package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the module is not in deterministic form: {0}")]
pub struct NotDeterministic(&'static str);

impl BorshDeserialize for BcuModule {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        Self::from_arranged(BcuModuleTables::deserialize_reader(reader)?)
            .map_err(|fault| std::io::Error::new(std::io::ErrorKind::InvalidData, fault))
    }
}

/// The tables of a [`BcuModule`], in whatever order they were filled in.
///
/// This is what lowering builds and what a reader of a module reads. As a
/// value of its own it is a module under construction.
///
/// # Not deterministic
///
/// Nothing about the order of these tables is defined. Lowering numbers
/// dependencies and imports as it meets them and orders a union's members by
/// session-local ids, so two builds of the same package can give tables that
/// differ in their slots, their ids, their bytes and under `==`, and mean the
/// same thing. Do not store, hash or sign tables, and do not compare the
/// tables of two builds: [`finish`](Self::finish) them and use the
/// [`BcuModule`]s. The digests and the artifact encoding are on [`BcuModule`]
/// alone for that reason.
///
/// Reading through a [`BcuModule`]'s `Deref` is the exception: those tables
/// are in deterministic form, and so is everything read from them.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct BcuModuleTables {
    /// SHA-256 payload digest of this package's `.bmeta` (`BcuMeta::payload_digest`).
    pub meta_digest: Digest,
    pub compiler_version: String,
    /// The version the package's manifest claims. The `.bmeta` leaves it out,
    /// so that a new version with the same interface does not recompile the
    /// package's dependents.
    pub claimed_version: Option<String>,
    /// Dependency table: `DepSlot(0)` = SELF, of which the table stores only
    /// its edges; `DepSlot(k)` = `dependencies[k - 1]`.
    pub dependencies: Dependencies,

    pub files: Vec<String>,
    /// Line-start byte offsets (`[0, pos_after_nl_1, ...]`) for each file in
    /// [`Self::files`], parallel to [`Self::files`].
    pub file_line_starts: Vec<Vec<u32>>,
    /// Owning dependency slot for each foreign file entry in [`Self::files`]
    /// (for example, spans pulled in from dependencies by cross-package O2
    /// inlining), disambiguating identical relative paths such as `main.baml`
    /// across distinct dependencies.
    pub foreign_file_owners: Vec<(BcuFileId, DepSlot)>,
    /// Nominal type definitions (`Class` | `Enum` | `Interface` | `RecursiveTypeAlias`).
    ///
    /// `locals` carry [`LocalTypeDef`] (path + runtime declaration metadata omitted
    /// from `.bmeta`); `imports` carry [`TypeDefRef`] (may carry [`DepSlot::SELF`]
    /// for `Session.eval` submissions).
    pub type_defs: SymbolTable<TypeDef, LocalTypeDef, TypeDefRef>,
    pub globals: SymbolTable<Global, LocalGlobal, GlobalRef>,
    pub funcs: SymbolTable<Func, LocalFunc, FuncKey>,

    pub impl_rules: Vec<ImplRule>,
    pub init_func: Option<FuncId>,
    /// Well-known `baml.*` builtin type identities recorded by the compiler when
    /// lowering `LangPackage::Baml` (empty for all other packages).
    pub well_known_types: Vec<(WellKnownType, TypeDefId)>,
}

/// Pure-wire tag for well-known `baml.*` builtin classes and `baml.ops.Ordering`
/// carried in `.bcu` and relocated by `baml_mir_linker` into `LinkedMirProgram`.
///
/// Populated exhaustively from `baml_std` when lowering `LangPackage::Baml` so
/// downstream backends (`baml_cranelift`) resolve well-known types purely by ID
/// with zero hardcoded class/namespace strings.
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
#[borsh(use_discriminant = true)]
pub enum WellKnownType {
    DivisionByZero = 0,
    IndexOutOfBounds = 1,
    InvalidFieldAccess = 2,
    MapKeyNotFound = 3,
    StackOverflow = 4,
    AssertionFailed = 5,
    Unreachable = 6,
    Cancelled = 7,
    UserPanic = 8,
    Exit = 9,
    AllocFailure = 10,
    HostUnavailable = 11,
    NegativeBitShift = 12,
    SdkPanic = 13,
    HostContractViolation = 14,
    Todo = 15,
    ReentrantLock = 16,
    Deadlock = 17,
    InvalidArgument = 18,
    ErrorContext = 19,
    StackTrace = 20,
    StackFrame = 21,
    JsonParseError = 22,
    JsonDecodeError = 23,
    JsonSerializationError = 24,
    DefaultHasher = 25,
    OsThread = 26,
    OrderingEnum = 27,
}

impl WellKnownType {
    /// Every [`WellKnownType`] variant in discriminant order.
    pub const ALL: &'static [WellKnownType] = &[
        Self::DivisionByZero,
        Self::IndexOutOfBounds,
        Self::InvalidFieldAccess,
        Self::MapKeyNotFound,
        Self::StackOverflow,
        Self::AssertionFailed,
        Self::Unreachable,
        Self::Cancelled,
        Self::UserPanic,
        Self::Exit,
        Self::AllocFailure,
        Self::HostUnavailable,
        Self::NegativeBitShift,
        Self::SdkPanic,
        Self::HostContractViolation,
        Self::Todo,
        Self::ReentrantLock,
        Self::Deadlock,
        Self::InvalidArgument,
        Self::ErrorContext,
        Self::StackTrace,
        Self::StackFrame,
        Self::JsonParseError,
        Self::JsonDecodeError,
        Self::JsonSerializationError,
        Self::DefaultHasher,
        Self::OsThread,
        Self::OrderingEnum,
    ];

    /// The canonical `baml.*` [`LangItem`] path for this well-known type.
    pub const fn lang_item(self) -> LangItem {
        match self {
            Self::DivisionByZero => lang_item!(Baml: panics.DivisionByZero),
            Self::IndexOutOfBounds => lang_item!(Baml: panics.IndexOutOfBounds),
            Self::InvalidFieldAccess => lang_item!(Baml: panics.InvalidFieldAccess),
            Self::MapKeyNotFound => lang_item!(Baml: panics.MapKeyNotFound),
            Self::StackOverflow => lang_item!(Baml: panics.StackOverflow),
            Self::AssertionFailed => lang_item!(Baml: panics.AssertionFailed),
            Self::Unreachable => lang_item!(Baml: panics.Unreachable),
            Self::Cancelled => lang_item!(Baml: panics.Cancelled),
            Self::UserPanic => lang_item!(Baml: panics.UserPanic),
            Self::Exit => lang_item!(Baml: panics.Exit),
            Self::AllocFailure => lang_item!(Baml: panics.AllocFailure),
            Self::HostUnavailable => lang_item!(Baml: panics.HostUnavailable),
            Self::NegativeBitShift => lang_item!(Baml: panics.NegativeBitShift),
            Self::SdkPanic => lang_item!(Baml: panics.SdkPanic),
            Self::HostContractViolation => lang_item!(Baml: panics.HostContractViolation),
            Self::Todo => lang_item!(Baml: panics.Todo),
            Self::ReentrantLock => lang_item!(Baml: panics.ReentrantLock),
            Self::Deadlock => lang_item!(Baml: panics.Deadlock),
            Self::InvalidArgument => lang_item!(Baml: errors.InvalidArgument),
            Self::ErrorContext => lang_item!(Baml: errors.Context),
            Self::StackTrace => lang_item!(Baml: errors.StackTrace),
            Self::StackFrame => lang_item!(Baml: errors.StackFrame),
            Self::JsonParseError => lang_item!(Baml: json.ParseError),
            Self::JsonDecodeError => lang_item!(Baml: json.DecodeError),
            Self::JsonSerializationError => lang_item!(Baml: json.SerializationError),
            Self::DefaultHasher => lang_item!(Baml: hash.DefaultHasher),
            Self::OsThread => lang_item!(Baml: sys.OsThread),
            Self::OrderingEnum => lang_item!(Baml: ops.Ordering),
        }
    }

    /// Expected ordered field names for class variants (`None` for [`Self::OrderingEnum`]).
    ///
    /// Validated against `LocalClassDecl::fields` when lowering `LangPackage::Baml`
    /// so any field rename/reorder in `baml_std/baml/` fails compilation immediately.
    pub const fn expected_fields(self) -> Option<&'static [&'static str]> {
        match self {
            Self::DivisionByZero => Some(&["dividend"]),
            Self::IndexOutOfBounds => Some(&["index", "length"]),
            Self::InvalidFieldAccess => Some(&["field_index", "field_count"]),
            Self::MapKeyNotFound => Some(&["key"]),
            Self::StackOverflow
            | Self::AssertionFailed
            | Self::Unreachable
            | Self::Cancelled
            | Self::UserPanic
            | Self::AllocFailure
            | Self::NegativeBitShift
            | Self::SdkPanic
            | Self::Todo
            | Self::ReentrantLock
            | Self::Deadlock
            | Self::InvalidArgument
            | Self::JsonParseError => Some(&["message"]),
            Self::Exit => Some(&["code"]),
            Self::HostUnavailable => Some(&["resource", "message"]),
            Self::HostContractViolation => Some(&["message", "class_name", "language"]),
            Self::ErrorContext => Some(&["error", "stack_trace", "cause"]),
            Self::StackTrace => Some(&["frames"]),
            Self::StackFrame => Some(&["file", "line", "function_name"]),
            Self::JsonDecodeError => Some(&["message", "path"]),
            Self::JsonSerializationError => Some(&["message", "path", "reason"]),
            Self::DefaultHasher | Self::OsThread => Some(&[]),
            Self::OrderingEnum => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FuncKey {
    Free(WireName),
    Method {
        class: TypeDefId,
        name: Name,
    },
    InterfaceDefault {
        interface: TypeDefId,
        name: Name,
    },
    DefaultImplMethod {
        interface: TypeDefId,
        name: Name,
    },
    ImplMethod {
        slot: DepSlot,
        impl_key: Box<ImplKey>,
        name: Name,
    },
    GlobalInit(GlobalId),
    PackageInit,
    /// Zero-arg pure thunk synthesizing a fresh typed tag instance attached to
    /// `owner` (a local class or enum), optional member index (field/variant),
    /// and tag index in declaration order.
    TagThunk {
        owner: TypeDefId,
        member: Option<u32>,
        index: u32,
    },
    /// Zero-arg pure thunk synthesizing a fresh typed tag instance attached to
    /// the local function `function`, by tag index in declaration order.
    FunctionTagThunk {
        function: Box<FuncKey>,
        index: u32,
    },
}

/// One typed tag attached to a class, class field, enum, enum variant, or
/// function.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalTagEntry {
    pub tag_class: TypeDefId,
    pub thunk: FuncId,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalTypeDef {
    pub namespace: Vec<Name>,
    pub name: Name,
    pub decl: LocalTypeDecl,
}

/// Runtime declaration metadata carried in `.bcu` so emission and grafting need
/// zero Salsa queries and `.bmeta` stays minimal.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum LocalTypeDecl {
    Class(LocalClassDecl),
    Enum(LocalEnumDecl),
    Interface(LocalInterfaceDecl),
    /// A recursive type alias (non-recursive aliases expand during lowering).
    RecursiveTypeAlias {
        definition: RealizedTy,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct RustClassMeta {
    /// `None` for bare `rust class` (default crate); `Some(name)` for `rust "<name>" class`.
    pub crate_name: Option<Name>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[allow(non_snake_case)]
pub struct LocalClassDecl {
    pub fields: Vec<LocalClassField>,
    pub docstring: Option<String>,
    pub redact: bool,
    /// True iff the class declares an in-body `implements baml.panics.Panic {}`.
    pub is_panic: bool,
    pub declared_crossing: ClassCrossing,
    pub media: Option<MediaKind>,
    pub rust_type__vm_only: Option<RustPayloadKind>,
    pub rust: Option<RustClassMeta>,
    pub generic_param_count: u32,
    pub methods: Vec<(Name, FuncId)>,
    pub drop_hook: Option<FuncId>,
    pub tags: Vec<LocalTagEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct LocalClassField {
    pub name: Name,
    pub ty: RuntimeTy,
    pub template: TyTemplate,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub skip: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub json_omit_null: bool,
    pub redact: bool,
    pub tags: Vec<LocalTagEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalEnumDecl {
    pub variants: Vec<LocalEnumVariant>,
    pub docstring: Option<String>,
    pub tags: Vec<LocalTagEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalEnumVariant {
    pub name: Name,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub skip: bool,
    pub json_rename: Option<String>,
    pub tags: Vec<LocalTagEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceDecl {
    pub args: Vec<(Name, Vec<RuntimeInterface>)>,
    pub requires: Vec<RuntimeInterface>,
    pub assoc: Vec<(Name, Option<RuntimeInterface>)>,
    /// Declared fields in dispatch-index order.
    pub fields: Vec<LocalInterfaceField>,
    /// Required methods followed by default methods, each group in declaration order.
    pub methods: Vec<LocalInterfaceMethod>,
    /// Conditional tuple-`Compare` fallback (`baml._compare_structural_default`),
    /// present only on `baml.ops.Compare`.
    pub tuple_compare_default: Option<FuncId>,
    /// Universal `default implements<T> I for T` method bodies (`(method_name, func_id)`
    /// pairs), if this interface's owning package defines one (BEP-104).
    /// `Some(vec)` marks that every type unconditionally implements this interface
    /// through this fallback when no explicit `implements` block applies.
    pub default_impl: Option<Vec<(Name, FuncId)>>,
    /// True when the interface carries `//baml:in_class_only`.
    pub in_class_only: bool,
}

impl LocalInterfaceDecl {
    pub fn method_default(&self, method: &LocalInterfaceMethod) -> Option<FuncId> {
        method.default.or_else(|| {
            (method.name.as_str() == "cmp")
                .then_some(self.tuple_compare_default)
                .flatten()
        })
    }

    /// The fallback implementation of `method` provided by `default implements<T> I for T`
    /// (falling back to the interface's own default method body if the `default implements`
    /// block inherits it), or `None` if this interface has no `default implements`.
    pub fn default_impl_method(&self, method: &LocalInterfaceMethod) -> Option<FuncId> {
        let methods = self.default_impl.as_ref()?;
        methods
            .iter()
            .find(|(n, _)| n == &method.name)
            .map(|&(_, f)| f)
            .or(method.default)
    }

    pub fn has_fallback_default(&self) -> bool {
        self.default_impl.is_some() || self.tuple_compare_default.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceField {
    pub name: Name,
    pub ty: RuntimeTy,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceMethod {
    pub name: Name,
    pub default: Option<FuncId>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalGlobal {
    pub namespace: Vec<Name>,
    pub name: Name,
    pub ty: RuntimeTy,
    pub span: Option<BcuSpan>,
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct LocalFunc {
    pub key: FuncKey,
    /// Declaring source file in [`BcuModuleTables::files`], when written in a file
    /// (`None` for synthesized package-wide hooks such as `$init` or builtins
    /// without a source file).
    pub file: Option<BcuFileId>,
    pub body: MirFunction,
    /// Typed `@` tags attached to this function, in declaration order.
    pub tags: Vec<LocalTagEntry>,
}

artifact_methods!(BcuModule, BcuModule, ".bcu");

impl BcuModule {
    pub fn has_rust(&self) -> bool {
        let has_function = self.funcs.locals().iter().any(|function| {
            matches!(
                function.body.kind,
                crate::mir::MirFunctionKind::Builtin { rust: Some(_), .. }
            )
        });
        let has_class = self
            .type_defs
            .locals()
            .iter()
            .any(|ty| matches!(&ty.decl, LocalTypeDecl::Class(class) if class.rust.is_some()));
        has_function || has_class
    }
}

#[cfg(test)]
mod well_known_type_tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn well_known_type_all_is_exhaustive_and_distinct() {
        assert_eq!(WellKnownType::ALL.len(), 28);
        let mut seen = HashSet::new();
        for (idx, &wk) in WellKnownType::ALL.iter().enumerate() {
            assert_eq!(wk as usize, idx, "ALL out of discriminant order at {wk:?}");
            let item = wk.lang_item();
            assert_eq!(item.package(), baml_base::LangPackage::Baml);
            assert!(seen.insert(item), "duplicate LangItem {item} for {wk:?}");
        }
    }
}
