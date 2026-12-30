//! `.bcu` wire schema: [`BcuModule`], local declaration metadata, [`FuncKey`],
//! and artifact envelope helpers.

use std::fmt;

use baml_base::{Name, RustPayloadKind};
use baml_type::{
    ClassCrossing, MediaKind, WireName,
    wire::{DepSlot, Dependencies, Digest},
};
use borsh::{BorshDeserialize, BorshSerialize};
use sha2::Digest as _;

use crate::{
    ids::{
        BcuFileId, BcuSpan, Func, FuncId, Global, GlobalId, GlobalRef, SymbolTable, TypeDef,
        TypeDefId, TypeDefRef,
    },
    mir::{
        ImplKey, ImplRule, MirFunction, MirVisitorMut, RealizedTy, RuntimeInterface, RuntimeTy,
        TyTemplate,
    },
};

/// A compiled BAML package (or `Session.eval` submission) in `.bcu` wire form.
///
/// Paired with `.bmeta` ([`crate::BcuMeta`]), a [`BcuModule`] carries all O0
/// MIR bodies, package-local `implements` rules, global initializer order, and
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
    /// The module's tables, to change and [`finish`](BcuModuleTables::finish) again.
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
    /// Compiler version that produced this `.bcu` (`COMPILER_VERSION`).
    pub compiler_version: String,
    /// The version the package's manifest claims. The `.bmeta` leaves it out,
    /// so that a new version with the same interface does not recompile the
    /// package's dependents.
    pub claimed_version: Option<String>,
    /// Dependency table: `DepSlot(0)` = SELF, of which the table stores only
    /// its edges; `DepSlot(k)` = `dependencies[k - 1]`.
    pub dependencies: Dependencies,

    // ── Local-first flat u32 symbol tables ─────────────────────────────────
    /// Package-relative source file paths (indexed by [`BcuFileId`]).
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
    /// Top-level global value slots (`const` / `let`).
    pub globals: SymbolTable<Global, LocalGlobal, GlobalRef>,
    /// Callables (`locals` carry [`LocalFunc`]; `imports` carry [`FuncKey`]).
    pub funcs: SymbolTable<Func, LocalFunc, FuncKey>,

    // ── Package-local rules & init hooks ───────────────────────────────────
    /// Strictly local `implements` rules for this package (pooled at link/graft time).
    pub impl_rules: Vec<ImplRule>,
    /// Ordered global initializers `(init_func, target_global)` in dependency order
    /// (used directly by `Session` step-by-step commits and `$init`).
    pub global_init_order: Vec<(FuncId, GlobalId)>,
    /// This package's `$init` function, if any (`None` for Session submissions).
    pub init_func: Option<FuncId>,
    /// This package's test initializer (`pkg.tests()`), if any.
    pub test_init: Option<FuncId>,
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
    // ── 16 `baml.panics.*` classes ───────────────────────────────────────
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
    // ── 4 `baml.errors.*` classes ────────────────────────────────────────
    InvalidArgument = 16,
    ErrorContext = 17,
    StackTrace = 18,
    StackFrame = 19,
    // ── 3 `baml.json.*` error classes ────────────────────────────────────
    JsonParseError = 20,
    JsonDecodeError = 21,
    JsonSerializationError = 22,
    // ── 1 `baml.hash.*` class ────────────────────────────────────────────
    DefaultHasher = 23,
    // ── 1 `baml.sys.*` class ─────────────────────────────────────────────
    OsThread = 24,
    // ── 1 `baml.ops.*` enum ──────────────────────────────────────────────
    OrderingEnum = 25,
}

impl WellKnownType {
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

/// Stable, source-location-free identity of a callable in a [`BcuModule`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FuncKey {
    /// Free function: full FQN (`DepSlot` + namespace path + name).
    Free(WireName),
    /// Inherent method on a class ([`TypeDefId`] resolves to its `WireName`).
    Method { class: TypeDefId, name: Name },
    /// Default method body on an interface ([`TypeDefId`] resolves to its `WireName`).
    InterfaceDefault { interface: TypeDefId, name: Name },
    /// Method provided by an interface's `default implements<T> I for T` (BEP-104).
    DefaultImplMethod { interface: TypeDefId, name: Name },
    /// Method provided by an `implements` block in `slot`.
    ImplMethod {
        slot: DepSlot,
        impl_key: Box<ImplKey>,
        name: Name,
    },
    /// Initializer for a top-level global ([`GlobalId`] resolves to its `WireName`).
    GlobalInit(GlobalId),
    /// This package's `$init`.
    PackageInit,
    /// This package's test initializer (`pkg.tests()`).
    TestInit,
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
    FunctionTagThunk { function: Box<FuncKey>, index: u32 },
}

/// One typed tag attached to a class, class field, enum, enum variant, or
/// function.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalTagEntry {
    /// Concrete tag class (`ClassObject` head).
    pub tag_class: TypeDefId,
    /// Zero-arg pure thunk returning a fresh instance of `tag_class`.
    pub thunk: FuncId,
}

/// A module-local nominal type definition with its runtime declaration metadata.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalTypeDef {
    /// Package-relative namespace path (empty for top-level declarations).
    pub namespace: Vec<Name>,
    /// Declaration's short name.
    pub name: Name,
    /// Runtime declaration metadata omitted from `.bmeta`.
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

/// Disjoint native metadata for a `rust class` declaration.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct RustClassMeta {
    /// `None` for bare `rust class` (default crate); `Some(name)` for `rust "<name>" class`.
    pub crate_name: Option<Name>,
}

/// Runtime metadata for a locally-declared class.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[allow(non_snake_case)]
pub struct LocalClassDecl {
    /// Runtime fields in slot order.
    pub fields: Vec<LocalClassField>,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub stream_done: bool,
    pub redact: bool,
    /// True iff the class declares an in-body `implements baml.panics.Panic {}`.
    pub is_panic: bool,
    pub declared_crossing: ClassCrossing,
    pub media: Option<MediaKind>,
    pub rust_type__vm_only: Option<RustPayloadKind>,
    /// Native metadata for `rust class` declarations (`Some(...)` for every
    /// `rust class`, `None` for plain classes).
    pub rust: Option<RustClassMeta>,
    pub generic_param_count: u32,
    /// Inherent methods in declaration order.
    pub methods: Vec<(Name, FuncId)>,
    /// Optional BEP-042 `cleanup` finalizer method.
    pub cleanup: Option<FuncId>,
    /// Typed `@` tags attached to this class, in declaration order.
    pub tags: Vec<LocalTagEntry>,
}

/// Runtime metadata for one field of a locally-declared class.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct LocalClassField {
    pub name: Name,
    /// Erased runtime type for codegen.
    pub ty: RuntimeTy,
    /// Templated type over the class's generic parameters.
    pub template: TyTemplate,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub skip: bool,
    pub stream_done: bool,
    pub must_exist: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub json_omit_null: bool,
    pub redact: bool,
    /// Typed `@` tags attached to this field, in declaration order.
    pub tags: Vec<LocalTagEntry>,
}

/// Runtime metadata for a locally-declared enum.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalEnumDecl {
    /// Variants in declaration (= discriminant) order.
    pub variants: Vec<LocalEnumVariant>,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    /// Typed `@` tags attached to this enum, in declaration order.
    pub tags: Vec<LocalTagEntry>,
}

/// Runtime metadata for one variant of a locally-declared enum.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalEnumVariant {
    pub name: Name,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub skip: bool,
    pub json_rename: Option<String>,
    /// Typed `@` tags attached to this variant, in declaration order.
    pub tags: Vec<LocalTagEntry>,
}

/// Runtime metadata for a locally-declared interface.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceDecl {
    /// Declared generic parameters and their interface bounds.
    pub args: Vec<(Name, Vec<RuntimeInterface>)>,
    /// Direct `requires` targets.
    pub requires: Vec<RuntimeInterface>,
    /// Declared associated types in declaration order, with optional interface bound.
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
    /// The default implementation of `method`: its own default body, else the
    /// conditional tuple-`Compare` helper for `cmp`.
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

    /// True if this interface has either a `default implements` or a conditional
    /// tuple-`Compare` fallback.
    pub fn has_fallback_default(&self) -> bool {
        self.default_impl.is_some() || self.tuple_compare_default.is_some()
    }
}

/// Runtime metadata for one field declared on an interface.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceField {
    pub name: Name,
    pub ty: RuntimeTy,
    pub docstring: Option<String>,
}

/// Runtime metadata for one method declared on an interface.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceMethod {
    pub name: Name,
    pub args: Vec<RuntimeTy>,
    pub kwargs: Vec<(Name, RuntimeTy)>,
    pub returns: RuntimeTy,
    pub errors: RuntimeTy,
    /// Default body [`FuncId`], if the interface supplies a default.
    pub default: Option<FuncId>,
}

/// A locally-declared top-level global binding (`const` / `let`).
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalGlobal {
    /// Package-relative namespace path (empty for top-level globals).
    pub namespace: Vec<Name>,
    /// Global's short name.
    pub name: Name,
    /// Runtime type of the global's value slot.
    pub ty: RuntimeTy,
    /// Source span of the declaration, if any.
    pub span: Option<BcuSpan>,
}

/// A locally-defined callable paired with its [`FuncKey`], optional source file,
/// and [`MirFunction`].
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
    /// Whether the package declares a `rust function` or a `rust class`.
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

    /// Span- and line-table-insensitive SHA-256 digest of this [`BcuModule`]
    /// for BEP-085 `compilation_unit_hash` derivation.
    ///
    /// Mirrors `bex_vm_types::identity::normalize_for_unit_hash`:
    /// - Omits `files` and `file_line_starts` so trailing stripped `test` blocks,
    ///   comments, or unreferenced test-only files cannot perturb the hash.
    /// - Normalizes each [`LocalFunc::file`] path (`\` -> `/`) by string value
    ///   rather than [`BcuFileId`] ordinal.
    /// - Strips all [`BcuSpan`] offsets (`LocalGlobal::span`, `MirFunction::span`,
    ///   `InlineScope::call_span`, `LocalDecl::{span, scope_span}`,
    ///   `BasicBlock::{span, terminator_span}`, `Statement::span`).
    pub fn semantic_digest(&self) -> Digest {
        struct Sha256Writer(sha2::Sha256);
        impl std::io::Write for Sha256Writer {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.update(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        struct StripSpans;
        impl MirVisitorMut for StripSpans {
            fn visit_span(&mut self, span: &mut Option<BcuSpan>) {
                *span = None;
            }
        }

        fn hash_borsh<T: BorshSerialize + ?Sized>(writer: &mut Sha256Writer, val: &T) {
            val.serialize(writer)
                .unwrap_or_else(|_| unreachable!("hashing BcuModule into Sha256 is infallible"));
        }

        let mut writer = Sha256Writer(sha2::Sha256::new());
        writer.0.update(b"baml-bcu-semantic-v1");

        hash_borsh(&mut writer, &self.meta_digest);
        hash_borsh(&mut writer, &self.compiler_version);
        hash_borsh(&mut writer, &self.claimed_version);
        hash_borsh(&mut writer, &self.dependencies);
        hash_borsh(&mut writer, &self.type_defs);

        // Globals with spans cleared.
        hash_borsh(
            &mut writer,
            &u32::try_from(self.globals.locals().len()).expect("globals fit u32"),
        );
        for g in self.globals.locals() {
            hash_borsh(&mut writer, &g.namespace);
            hash_borsh(&mut writer, &g.name);
            hash_borsh(&mut writer, &g.ty);
        }
        hash_borsh(&mut writer, self.globals.imports());

        // Functions with normalized `/`-separated source paths and spans cleared.
        hash_borsh(
            &mut writer,
            &u32::try_from(self.funcs.locals().len()).expect("funcs fit u32"),
        );
        for f in self.funcs.locals() {
            hash_borsh(&mut writer, &f.key);
            let norm_file: Option<String> = f
                .file
                .and_then(|fid| self.files.get(fid.as_usize()))
                .map(|p| p.replace('\\', "/"));
            hash_borsh(&mut writer, &norm_file);
            let mut stripped = f.body.clone();
            StripSpans.visit_function(&mut stripped);
            hash_borsh(&mut writer, &stripped);
            hash_borsh(&mut writer, &f.tags);
        }
        hash_borsh(&mut writer, self.funcs.imports());

        hash_borsh(&mut writer, &self.impl_rules);
        hash_borsh(&mut writer, &self.global_init_order);
        hash_borsh(&mut writer, &self.init_func);
        hash_borsh(&mut writer, &self.test_init);
        hash_borsh(&mut writer, &self.well_known_types);

        writer.0.finalize().into()
    }
}

impl BcuModuleTables {
    /// Render a deterministic, sigil-free, human-readable text view of this
    /// `.bcu` artifact using plain BAML syntax and MIR bodies.
    pub fn format_text(&self) -> String {
        crate::module_text::format_bcu_module(self)
    }
}

impl fmt::Display for BcuModuleTables {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::module_text::fmt_bcu_module(self, f)
    }
}

impl fmt::Display for BcuModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
