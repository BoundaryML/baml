//! `.bcu` wire schema: [`BcuModule`], local declaration metadata, [`FuncKey`],
//! and artifact envelope helpers.

use std::fmt;

use baml_base::{Name, RustPayloadKind};
use baml_type::{
    ClassCrossing, MediaKind, StructuralInterface, WireName,
    wire::{DepSlot, Digest, Locator},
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
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct BcuModule {
    /// SHA-256 payload digest of this package's `.bmeta` (`BcuMeta::payload_digest`).
    pub meta_digest: Digest,
    /// Compiler version that produced this `.bcu` (`COMPILER_VERSION`).
    pub compiler_version: String,
    /// Dependency table: `DepSlot(0)` = SELF (implicit), `DepSlot(k)` = `dependencies[k - 1]`.
    pub dependencies: Vec<Locator>,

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
    // ── 15 `baml.panics.*` classes ───────────────────────────────────────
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
    // ── 4 `baml.errors.*` classes ────────────────────────────────────────
    InvalidArgument = 15,
    ErrorContext = 16,
    StackTrace = 17,
    StackFrame = 18,
    // ── 3 `baml.json.*` error classes ────────────────────────────────────
    JsonParseError = 19,
    JsonDecodeError = 20,
    JsonSerializationError = 21,
    // ── 1 `baml.hash.*` class ────────────────────────────────────────────
    DefaultHasher = 22,
    // ── 1 `baml.ops.*` enum ──────────────────────────────────────────────
    OrderingEnum = 23,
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
            Self::DefaultHasher => Some(&[]),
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
}

/// Runtime metadata for a locally-declared enum.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalEnumDecl {
    /// Variants in declaration (= discriminant) order.
    pub variants: Vec<LocalEnumVariant>,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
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
    /// Shared native structural default implementation (`kind`, `(method_name, func_id)`
    /// pairs), if this is a structural language interface (e.g. `Equals`, `ToJson`).
    pub structural_default: Option<(StructuralInterface, Vec<(Name, FuncId)>)>,
    /// True when the interface carries `//baml:in_class_only`.
    pub in_class_only: bool,
}

impl LocalInterfaceDecl {
    /// The default implementation of `method`: its own default body, else the
    /// structural default's.
    pub fn method_default(&self, method: &LocalInterfaceMethod) -> Option<FuncId> {
        method.default.or_else(|| {
            let (_, methods) = self.structural_default.as_ref()?;
            methods
                .iter()
                .find(|(n, _)| n == &method.name)
                .map(|&(_, f)| f)
        })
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
    /// Declaring source file in [`BcuModule::files`], when written in a file
    /// (`None` for synthesized package-wide hooks such as `$init` or builtins
    /// without a source file).
    pub file: Option<BcuFileId>,
    pub body: MirFunction,
}

impl BcuModule {
    /// Wrap this `.bcu` payload in a versioned, integrity-checked
    /// [`baml_artifact`] envelope.
    pub fn encode_artifact(&self) -> Result<Vec<u8>, baml_artifact::Error> {
        baml_artifact::encode(baml_artifact::ArtifactKind::BcuModule, self)
    }

    /// Validate and decode a `.bcu` payload from a versioned
    /// [`baml_artifact`] envelope.
    pub fn decode_artifact(bytes: &[u8]) -> Result<Self, baml_artifact::Error> {
        baml_artifact::decode(baml_artifact::ArtifactKind::BcuModule, bytes)
    }

    /// SHA-256 digest over the canonical Borsh payload of this [`BcuModule`].
    ///
    /// Matches [`baml_artifact::payload_digest`] on [`Self::encode_artifact`].
    pub fn payload_digest(&self) -> Digest {
        let bytes =
            borsh::to_vec(self).unwrap_or_else(|_| unreachable!("a BcuModule always serializes"));
        sha2::Sha256::digest(&bytes).into()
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
        }
        hash_borsh(&mut writer, self.funcs.imports());

        hash_borsh(&mut writer, &self.impl_rules);
        hash_borsh(&mut writer, &self.global_init_order);
        hash_borsh(&mut writer, &self.init_func);
        hash_borsh(&mut writer, &self.test_init);
        hash_borsh(&mut writer, &self.well_known_types);

        writer.0.finalize().into()
    }

    /// Render a deterministic, sigil-free, human-readable text view of this
    /// `.bcu` artifact using plain BAML syntax and MIR bodies.
    pub fn format_text(&self) -> String {
        crate::module_text::format_bcu_module(self)
    }
}

impl fmt::Display for BcuModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::module_text::fmt_bcu_module(self, f)
    }
}
