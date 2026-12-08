//! `.bcu` wire schema: [`BcuModule`], local declaration metadata, [`FuncKey`],
//! artifact envelope helpers, and structural validation.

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
        BcuFileId, BcuSpan, Func, FuncId, Global, GlobalId, GlobalRef, SymbolTable, TableEntry,
        TypeDef, TypeDefId, TypeDefRef,
    },
    mir::{
        BasicBlock, BlockId, BoundFrame, CellId, Constant, ImplKey, ImplRule, InlineCallee, Local,
        MirFunction, MirFunctionBody, MirFunctionKind, Operand, Place, RealizedTy,
        RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature, RuntimeTy, Rvalue,
        StatementKind, SwitchKey, Terminator, TyTemplate, TyTemplateInterface, TypeTest,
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
    /// Where each local type is declared: every class, enum, interface and
    /// type alias, the non-recursive aliases (which have no [`LocalTypeDef`])
    /// included. SDK generators order their output by it. Like every span it
    /// is left out of [`Self::semantic_digest`].
    pub type_spans: Vec<LocalTypeSpan>,
    /// Well-known `baml.*` builtin type identities recorded by the compiler when
    /// lowering `LangPackage::Baml` (empty for all other packages).
    pub well_known_types: Vec<(WellKnownType, TypeDefId)>,
}

/// Where a local type is declared ([`BcuModule::type_spans`]).
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalTypeSpan {
    /// Package-relative namespace path (empty for top-level declarations).
    pub namespace: Vec<Name>,
    /// Declaration's short name.
    pub name: Name,
    /// The declaration's span.
    pub span: BcuSpan,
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
#[allow(non_snake_case, clippy::struct_excessive_bools)]
pub struct LocalClassDecl {
    /// Runtime fields in slot order.
    pub fields: Vec<LocalClassField>,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub stream_done: bool,
    pub redact: bool,
    /// True iff the class declares an in-body `implements baml.errors.Panic {}`.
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
    /// The class's own `@@json.omit_nulls`. Each optional field's
    /// `json_omit_null` is what the runtime reads; SDK generators read this
    /// flag and decide optionality on their own types.
    pub json_omit_nulls: bool,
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

/// Structural invariant violation detected by [`BcuModule::validate`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BcuValidationError {
    #[error("dependency slot {slot} has invalid transitive via slot {via}")]
    InvalidTransitiveDep { slot: u32, via: u32 },
    #[error("{context}: dependency slot {slot} is out of bounds (dependencies len = {len})")]
    DepSlotOutOfBounds {
        context: String,
        slot: u32,
        len: usize,
    },
    #[error("{context}: imported entry uses DepSlot::SELF, which is only allowed for sessions")]
    SelfImportNotAllowed { context: String },
    #[error("{context}: local function key uses non-self dependency slot {slot}")]
    LocalFuncNonSelfSlot { context: String, slot: u32 },
    #[error("{context}: {kind} cannot appear as an imported function")]
    InvalidImportedFuncKey { context: String, kind: &'static str },
    #[error("{context}: TypeDefId({id}) out of bounds (len = {len})")]
    TypeDefOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: GlobalId({id}) out of bounds (len = {len})")]
    GlobalOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: GlobalId({id}) must be local (local_len = {local_len})")]
    GlobalNotLocal {
        context: String,
        id: u32,
        local_len: usize,
    },
    #[error("{context}: FuncId({id}) out of bounds (len = {len})")]
    FuncOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: FuncId({id}) must be local (local_len = {local_len})")]
    FuncNotLocal {
        context: String,
        id: u32,
        local_len: usize,
    },
    #[error("{context}: BcuFileId({id}) out of bounds (files len = {len})")]
    FileOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("file_line_starts len ({line_starts_len}) != files len ({files_len})")]
    FileLineStartsLenMismatch {
        files_len: usize,
        line_starts_len: usize,
    },
    #[error(
        "file_line_starts[{file_idx}] must be non-empty, start with 0, and be strictly ascending"
    )]
    InvalidFileLineStarts { file_idx: usize },
    #[error("{context}: invalid span range start ({start}) > end ({end})")]
    InvalidSpanRange {
        context: String,
        start: u32,
        end: u32,
    },
    #[error("{context}: BlockId({id}) out of bounds (blocks len = {len})")]
    BlockOutOfBounds {
        context: String,
        id: usize,
        len: usize,
    },
    #[error("{context}: block at index {index} has mismatched id BlockId({actual})")]
    BlockIdMismatch {
        context: String,
        index: usize,
        actual: usize,
    },
    #[error("{context}: Local({id}) out of bounds (locals len = {len})")]
    LocalOutOfBounds {
        context: String,
        id: usize,
        len: usize,
    },
    #[error("{context}: capture index {index} out of bounds (captures len = {len})")]
    CaptureOutOfBounds {
        context: String,
        index: usize,
        len: usize,
    },
    #[error("{context}: lambda index {index} out of bounds (lambdas len = {len})")]
    LambdaOutOfBounds {
        context: String,
        index: usize,
        len: usize,
    },
    #[error("{context}: InlineScopeId({id}) out of bounds (inline_scopes len = {len})")]
    InlineScopeOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: InlineScopeId({id}) participates in a parent cycle")]
    InlineScopeCycle { context: String, id: u32 },
    #[error("{context}: {message}")]
    InvalidConstantFuncKind { context: String, message: String },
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
    ///   `InlineScope::call_span`, `LocalDecl::{span, scope_span}`, `Statement::span`),
    ///   and leaves out [`Self::type_spans`].
    /// - Keeps `RuntimeSignature::param_defaults`: a default carries no
    ///   position, and the callee's own prologue already evaluates it, so it
    ///   moves this digest exactly when the body does. A dependent never
    ///   reads it (its `.bmeta` records only that a parameter has a default).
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

        fn strip_mir_spans(func: &mut MirFunction) {
            func.span = None;
            for scope in &mut func.inline_scopes {
                scope.call_span = None;
            }
            if let MirFunctionKind::Bytecode(body) = &mut func.kind {
                for local in &mut body.locals {
                    local.span = None;
                    local.scope_span = None;
                }
                for block in &mut body.blocks {
                    for stmt in &mut block.statements {
                        stmt.span = None;
                    }
                }
            }
            for lambda in &mut func.lambdas {
                strip_mir_spans(lambda);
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
            strip_mir_spans(&mut stripped);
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

    /// Verify all internal table bounds, span ranges, CFG references, and
    /// local/import invariants.
    ///
    /// Pass `allow_self_imports = false` for compiled packages (rejects
    /// imported entries carrying [`DepSlot::SELF`]), and
    /// `allow_self_imports = true` for `Session.eval` submissions (which
    /// import declarations from earlier submissions at [`DepSlot::SELF`]).
    pub fn validate(&self, allow_self_imports: bool) -> Result<(), BcuValidationError> {
        let validator = Validator {
            module: self,
            allow_self_imports,
        };
        validator.validate()
    }

    /// Render a deterministic, sigil-free, human-readable text view of this
    /// `.bcu` artifact using plain BAML syntax and MIR bodies.
    pub fn format_text(&self) -> String {
        crate::module_text::format_bcu_module(self)
    }

    /// Look up a local function by its [`FuncId`].
    pub fn local_func(&self, id: FuncId) -> Option<&LocalFunc> {
        self.funcs.get_local(id)
    }

    /// Find a local function matching `key`.
    pub fn find_local_func(&self, key: &FuncKey) -> Option<(FuncId, &LocalFunc)> {
        self.funcs.iter_locals().find(|(_, lf)| &lf.key == key)
    }
}

impl fmt::Display for BcuModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::module_text::fmt_bcu_module(self, f)
    }
}

struct Validator<'a> {
    module: &'a BcuModule,
    allow_self_imports: bool,
}

impl Validator<'_> {
    fn validate(&self) -> Result<(), BcuValidationError> {
        // 1. Dependency table topological ordering.
        for (index, locator) in self.module.dependencies.iter().enumerate() {
            if let Locator::Transitive { via, .. } = locator {
                let valid = via
                    .dependency_index()
                    .is_some_and(|via_idx| via_idx < index);
                if !valid {
                    return Err(BcuValidationError::InvalidTransitiveDep {
                        slot: DepSlot::of_dependency_index(index).0,
                        via: via.0,
                    });
                }
            }
        }

        // 1b. File line-starts table matches files table 1-to-1 and each entry
        // is non-empty, starts with 0, and is strictly ascending.
        if self.module.file_line_starts.len() != self.module.files.len() {
            return Err(BcuValidationError::FileLineStartsLenMismatch {
                files_len: self.module.files.len(),
                line_starts_len: self.module.file_line_starts.len(),
            });
        }
        for (file_idx, starts) in self.module.file_line_starts.iter().enumerate() {
            if starts.first() != Some(&0) || starts.windows(2).any(|w| w[0] >= w[1]) {
                return Err(BcuValidationError::InvalidFileLineStarts { file_idx });
            }
        }

        // 2. TypeDef table.
        for (id, local_ty) in self.module.type_defs.iter_locals() {
            let ctx = format!("local type_def {}", id.raw());
            self.validate_local_type_decl(&local_ty.decl, &ctx)?;
        }
        for (id, import_ref) in self.module.type_defs.iter_imports() {
            let ctx = format!("imported type_def {}", id.raw());
            self.check_import_slot(import_ref.wire_name().slot(), &ctx)?;
        }

        // 3. Global table.
        for (id, local_global) in self.module.globals.iter_locals() {
            let ctx = format!("local global {}", id.raw());
            self.check_runtime_ty(&local_global.ty, &ctx)?;
            self.check_opt_span(local_global.span, &ctx)?;
        }
        for (id, import_ref) in self.module.globals.iter_imports() {
            let ctx = format!("imported global {}", id.raw());
            self.check_import_slot(import_ref.wire_name().slot(), &ctx)?;
        }

        // 4. Func table.
        for (id, local_func) in self.module.funcs.iter_locals() {
            let ctx = format!("local func {}", id.raw());
            if let Some(file) = local_func.file {
                self.check_file_id(file, &ctx)?;
            }
            self.validate_local_func_key(&local_func.key, &ctx)?;
            self.validate_mir_function(&local_func.body, &ctx)?;
        }
        for (id, import_key) in self.module.funcs.iter_imports() {
            let ctx = format!("imported func {}", id.raw());
            self.validate_imported_func_key(import_key, &ctx)?;
        }

        // 5. Impl rules.
        for (idx, rule) in self.module.impl_rules.iter().enumerate() {
            let ctx = format!("impl_rule {idx}");
            self.validate_impl_rule(rule, &ctx)?;
        }

        // 6. Init hooks.
        for (idx, &(init_fn, target_global)) in self.module.global_init_order.iter().enumerate() {
            let ctx = format!("global_init_order[{idx}]");
            self.check_local_func_id(init_fn, &ctx)?;
            self.check_local_global_id(target_global, &ctx)?;
        }
        if let Some(init_fn) = self.module.init_func {
            self.check_local_func_id(init_fn, "init_func")?;
        }
        if let Some(test_init) = self.module.test_init {
            self.check_local_func_id(test_init, "test_init")?;
        }
        for &(wk, tid) in &self.module.well_known_types {
            let ctx = format!("well_known_types[{wk:?}]");
            self.check_type_def_id(tid, &ctx)?;
        }

        // Type declaration spans.
        for (idx, type_span) in self.module.type_spans.iter().enumerate() {
            self.check_opt_span(Some(type_span.span), &format!("type_spans[{idx}]"))?;
        }

        Ok(())
    }

    fn check_import_slot(&self, slot: DepSlot, context: &str) -> Result<(), BcuValidationError> {
        if slot.is_self() {
            if self.allow_self_imports {
                return Ok(());
            }
            return Err(BcuValidationError::SelfImportNotAllowed {
                context: context.to_owned(),
            });
        }
        let Some(index) = slot.dependency_index() else {
            unreachable!("non-self DepSlot has dependency_index");
        };
        if index >= self.module.dependencies.len() {
            return Err(BcuValidationError::DepSlotOutOfBounds {
                context: context.to_owned(),
                slot: slot.0,
                len: self.module.dependencies.len(),
            });
        }
        Ok(())
    }

    fn check_type_def_id(&self, id: TypeDefId, context: &str) -> Result<(), BcuValidationError> {
        if self.module.type_defs.contains(id) {
            Ok(())
        } else {
            Err(BcuValidationError::TypeDefOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.type_defs.len(),
            })
        }
    }

    fn check_global_id(&self, id: GlobalId, context: &str) -> Result<(), BcuValidationError> {
        if self.module.globals.contains(id) {
            Ok(())
        } else {
            Err(BcuValidationError::GlobalOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.globals.len(),
            })
        }
    }

    fn check_local_global_id(&self, id: GlobalId, context: &str) -> Result<(), BcuValidationError> {
        if self.module.globals.is_local(id) {
            Ok(())
        } else if !self.module.globals.contains(id) {
            Err(BcuValidationError::GlobalOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.globals.len(),
            })
        } else {
            Err(BcuValidationError::GlobalNotLocal {
                context: context.to_owned(),
                id: id.raw(),
                local_len: self.module.globals.local_len(),
            })
        }
    }

    fn check_func_id(&self, id: FuncId, context: &str) -> Result<(), BcuValidationError> {
        if self.module.funcs.contains(id) {
            Ok(())
        } else {
            Err(BcuValidationError::FuncOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.funcs.len(),
            })
        }
    }

    fn check_local_func_id(&self, id: FuncId, context: &str) -> Result<(), BcuValidationError> {
        if self.module.funcs.is_local(id) {
            Ok(())
        } else if !self.module.funcs.contains(id) {
            Err(BcuValidationError::FuncOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.funcs.len(),
            })
        } else {
            Err(BcuValidationError::FuncNotLocal {
                context: context.to_owned(),
                id: id.raw(),
                local_len: self.module.funcs.local_len(),
            })
        }
    }

    fn check_file_id(&self, id: BcuFileId, context: &str) -> Result<(), BcuValidationError> {
        if id.as_usize() < self.module.files.len() {
            Ok(())
        } else {
            Err(BcuValidationError::FileOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.files.len(),
            })
        }
    }

    fn check_opt_span(
        &self,
        span: Option<BcuSpan>,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        if let Some(span) = span {
            self.check_file_id(span.file, context)?;
            if span.start > span.end {
                return Err(BcuValidationError::InvalidSpanRange {
                    context: context.to_owned(),
                    start: span.start,
                    end: span.end,
                });
            }
        }
        Ok(())
    }

    fn check_runtime_ty(&self, ty: &RuntimeTy, context: &str) -> Result<(), BcuValidationError> {
        let mut bad = None;
        ty.visit_heads(&mut |&id| {
            if bad.is_none() && !self.module.type_defs.contains(id) {
                bad = Some(id);
            }
        });
        if let Some(id) = bad {
            return Err(BcuValidationError::TypeDefOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.type_defs.len(),
            });
        }
        Ok(())
    }

    fn check_realized_ty(&self, ty: &RealizedTy, context: &str) -> Result<(), BcuValidationError> {
        let mut bad = None;
        ty.visit_heads(&mut |&id| {
            if bad.is_none() && !self.module.type_defs.contains(id) {
                bad = Some(id);
            }
        });
        if let Some(id) = bad {
            return Err(BcuValidationError::TypeDefOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.type_defs.len(),
            });
        }
        Ok(())
    }

    fn check_template(&self, ty: &TyTemplate, context: &str) -> Result<(), BcuValidationError> {
        let mut bad = None;
        ty.visit_heads(&mut |&id| {
            if bad.is_none() && !self.module.type_defs.contains(id) {
                bad = Some(id);
            }
        });
        if let Some(id) = bad {
            return Err(BcuValidationError::TypeDefOutOfBounds {
                context: context.to_owned(),
                id: id.raw(),
                len: self.module.type_defs.len(),
            });
        }
        Ok(())
    }

    fn check_runtime_interface(
        &self,
        iface: &RuntimeInterface,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        self.check_type_def_id(iface.name, context)?;
        for arg in &iface.generics {
            self.check_runtime_ty(arg, context)?;
        }
        for (_, assoc) in &iface.associated_types {
            self.check_runtime_ty(assoc, context)?;
        }
        Ok(())
    }

    fn check_template_interface(
        &self,
        iface: &TyTemplateInterface,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        self.check_type_def_id(iface.name, context)?;
        for arg in &iface.generics {
            self.check_template(arg, context)?;
        }
        for (_, assoc) in &iface.associated_types {
            self.check_template(assoc, context)?;
        }
        Ok(())
    }

    fn check_bound(
        &self,
        bound: &RuntimeInterfaceBound,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        self.check_type_def_id(bound.interface, context)?;
        for arg in &bound.args {
            self.check_template(arg, context)?;
        }
        for (_, assoc) in &bound.assoc {
            self.check_template(assoc, context)?;
        }
        Ok(())
    }

    fn check_impl_key(&self, key: &ImplKey, context: &str) -> Result<(), BcuValidationError> {
        self.check_type_def_id(key.interface, context)?;
        self.check_template(&key.for_ty_pattern, context)?;
        for arg in &key.interface_args {
            self.check_template(arg, context)?;
        }
        for bounds in &key.generic_param_bounds {
            for bound in bounds {
                self.check_bound(bound, context)?;
            }
        }
        Ok(())
    }

    fn validate_local_type_decl(
        &self,
        decl: &LocalTypeDecl,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match decl {
            LocalTypeDecl::Class(class) => {
                for field in &class.fields {
                    self.check_runtime_ty(&field.ty, context)?;
                    self.check_template(&field.template, context)?;
                }
                for &(_, method_id) in &class.methods {
                    self.check_func_id(method_id, context)?;
                }
                if let Some(cleanup_id) = class.cleanup {
                    self.check_func_id(cleanup_id, context)?;
                }
            }
            LocalTypeDecl::Enum(_) => {}
            LocalTypeDecl::Interface(iface) => {
                for (_, bounds) in &iface.args {
                    for bound in bounds {
                        self.check_runtime_interface(bound, context)?;
                    }
                }
                for req in &iface.requires {
                    self.check_runtime_interface(req, context)?;
                }
                for (_, assoc_bound) in &iface.assoc {
                    if let Some(assoc_bound) = assoc_bound {
                        self.check_runtime_interface(assoc_bound, context)?;
                    }
                }
                for field in &iface.fields {
                    self.check_runtime_ty(&field.ty, context)?;
                }
                for method in &iface.methods {
                    for arg in &method.args {
                        self.check_runtime_ty(arg, context)?;
                    }
                    for (_, kwarg) in &method.kwargs {
                        self.check_runtime_ty(kwarg, context)?;
                    }
                    self.check_runtime_ty(&method.returns, context)?;
                    self.check_runtime_ty(&method.errors, context)?;
                    if let Some(default_id) = method.default {
                        self.check_func_id(default_id, context)?;
                    }
                }
                if let Some((_, methods)) = &iface.structural_default {
                    for &(_, default_id) in methods {
                        self.check_func_id(default_id, context)?;
                    }
                }
            }
            LocalTypeDecl::RecursiveTypeAlias { definition } => {
                self.check_realized_ty(definition, context)?;
            }
        }
        Ok(())
    }

    fn validate_local_func_key(
        &self,
        key: &FuncKey,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match key {
            FuncKey::Free(wire) => {
                if !wire.slot().is_self() {
                    return Err(BcuValidationError::LocalFuncNonSelfSlot {
                        context: context.to_owned(),
                        slot: wire.slot().0,
                    });
                }
            }
            FuncKey::Method { class, .. } => {
                self.check_type_def_id(*class, context)?;
            }
            FuncKey::InterfaceDefault { interface, .. } => {
                self.check_type_def_id(*interface, context)?;
            }
            FuncKey::ImplMethod { slot, impl_key, .. } => {
                if !slot.is_self() {
                    return Err(BcuValidationError::LocalFuncNonSelfSlot {
                        context: context.to_owned(),
                        slot: slot.0,
                    });
                }
                self.check_impl_key(impl_key, context)?;
            }
            FuncKey::GlobalInit(global_id) => {
                self.check_local_global_id(*global_id, context)?;
            }
            FuncKey::PackageInit | FuncKey::TestInit => {}
        }
        Ok(())
    }

    fn validate_imported_func_key(
        &self,
        key: &FuncKey,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match key {
            FuncKey::Free(wire) => {
                self.check_import_slot(wire.slot(), context)?;
            }
            FuncKey::Method { class, .. } => {
                self.check_type_def_id(*class, context)?;
                if !self.allow_self_imports && self.module.type_defs.is_local(*class) {
                    return Err(BcuValidationError::SelfImportNotAllowed {
                        context: context.to_owned(),
                    });
                }
            }
            FuncKey::InterfaceDefault { interface, .. } => {
                self.check_type_def_id(*interface, context)?;
                if !self.allow_self_imports && self.module.type_defs.is_local(*interface) {
                    return Err(BcuValidationError::SelfImportNotAllowed {
                        context: context.to_owned(),
                    });
                }
            }
            FuncKey::ImplMethod { slot, impl_key, .. } => {
                self.check_import_slot(*slot, context)?;
                self.check_impl_key(impl_key, context)?;
            }
            FuncKey::GlobalInit(global_id) => {
                self.check_global_id(*global_id, context)?;
                if !self.allow_self_imports && self.module.globals.is_local(*global_id) {
                    return Err(BcuValidationError::SelfImportNotAllowed {
                        context: context.to_owned(),
                    });
                }
            }
            FuncKey::PackageInit => {
                return Err(BcuValidationError::InvalidImportedFuncKey {
                    context: context.to_owned(),
                    kind: "PackageInit",
                });
            }
            FuncKey::TestInit => {
                return Err(BcuValidationError::InvalidImportedFuncKey {
                    context: context.to_owned(),
                    kind: "TestInit",
                });
            }
        }
        Ok(())
    }

    fn validate_impl_rule(&self, rule: &ImplRule, context: &str) -> Result<(), BcuValidationError> {
        self.check_type_def_id(rule.interface, context)?;
        self.check_template(&rule.for_ty_pattern, context)?;
        for bounds in &rule.generic_param_bounds {
            for bound in bounds {
                self.check_bound(bound, context)?;
            }
        }
        for arg in &rule.interface_args {
            self.check_template(arg, context)?;
        }
        for (_, assoc) in &rule.interface_assoc {
            self.check_template(assoc, context)?;
        }
        for &(_, func_id) in &rule.methods {
            self.check_local_func_id(func_id, context)?;
        }
        Ok(())
    }

    fn validate_mir_function(
        &self,
        func: &MirFunction,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        self.check_opt_span(func.span, context)?;
        if let Some(sig) = &func.signature {
            self.validate_signature(sig, context)?;
        }
        self.validate_inline_scopes(func, context)?;

        if let MirFunctionKind::Bytecode(body) = &func.kind {
            self.validate_body(body, func.lambdas.len(), func.inline_scopes.len(), context)?;
        }

        for (idx, lambda) in func.lambdas.iter().enumerate() {
            let lambda_ctx = format!("{context} lambda[{idx}]");
            self.validate_mir_function(lambda, &lambda_ctx)?;
        }
        Ok(())
    }

    fn validate_signature(
        &self,
        sig: &RuntimeSignature,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        for param_ty in &sig.param_types {
            self.check_template(param_ty, context)?;
        }
        self.check_template(&sig.return_type, context)?;
        self.check_template(&sig.throws_type, context)?;
        for bounds in &sig.generic_param_bounds {
            for bound in bounds {
                self.check_bound(bound, context)?;
            }
        }
        Ok(())
    }

    fn validate_inline_scopes(
        &self,
        func: &MirFunction,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        let len = func.inline_scopes.len();
        for (idx, scope) in func.inline_scopes.iter().enumerate() {
            self.validate_inline_callee(&scope.callee, context)?;
            self.check_opt_span(scope.call_span, context)?;
            if let Some(parent) = scope.parent {
                if parent.as_usize() >= len {
                    return Err(BcuValidationError::InlineScopeOutOfBounds {
                        context: context.to_owned(),
                        id: parent.0,
                        len,
                    });
                }
            }
            // Cycle detection via bounded parent walk.
            let mut cursor = scope.parent;
            let mut steps = 0;
            while let Some(id) = cursor {
                if id.as_usize() == idx || steps >= len {
                    return Err(BcuValidationError::InlineScopeCycle {
                        context: context.to_owned(),
                        id: u32::try_from(idx).unwrap_or(u32::MAX),
                    });
                }
                steps += 1;
                cursor = func.inline_scopes.get(id.as_usize()).and_then(|s| s.parent);
            }
        }
        Ok(())
    }

    fn validate_inline_callee(
        &self,
        callee: &InlineCallee,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match callee {
            InlineCallee::Func(func_id) => self.check_func_id(*func_id, context),
            InlineCallee::Synthetic { parent, .. } => self.validate_inline_callee(parent, context),
        }
    }

    fn validate_body(
        &self,
        body: &MirFunctionBody,
        lambda_count: usize,
        inline_scope_count: usize,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        let block_count = body.blocks.len();
        let local_count = body.locals.len();
        let capture_count = body.captures.len();

        if block_count > 0 && body.entry.0 >= block_count {
            return Err(BcuValidationError::BlockOutOfBounds {
                context: context.to_owned(),
                id: body.entry.0,
                len: block_count,
            });
        }

        for local in &body.locals {
            self.check_runtime_ty(&local.ty, context)?;
            self.check_opt_span(local.span, context)?;
            self.check_opt_span(local.scope_span, context)?;
        }

        for capture in body.captures.iter().flatten() {
            self.check_runtime_ty(capture, context)?;
        }

        for (index, block) in body.blocks.iter().enumerate() {
            if block.id.0 != index {
                return Err(BcuValidationError::BlockIdMismatch {
                    context: context.to_owned(),
                    index,
                    actual: block.id.0,
                });
            }
            self.validate_block(
                block,
                block_count,
                local_count,
                capture_count,
                lambda_count,
                inline_scope_count,
                context,
            )?;
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_block(
        &self,
        block: &BasicBlock,
        block_count: usize,
        local_count: usize,
        capture_count: usize,
        lambda_count: usize,
        inline_scope_count: usize,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        let check_block = |id: BlockId| -> Result<(), BcuValidationError> {
            if id.0 < block_count {
                Ok(())
            } else {
                Err(BcuValidationError::BlockOutOfBounds {
                    context: context.to_owned(),
                    id: id.0,
                    len: block_count,
                })
            }
        };
        let check_local = |id: Local| -> Result<(), BcuValidationError> {
            if id.0 < local_count {
                Ok(())
            } else {
                Err(BcuValidationError::LocalOutOfBounds {
                    context: context.to_owned(),
                    id: id.0,
                    len: local_count,
                })
            }
        };

        self.check_opt_span(block.span, context)?;
        self.check_opt_span(block.terminator_span, context)?;
        if let Some(unwind) = block.unwind {
            check_block(unwind)?;
        }
        if let Some(handling) = block.handling {
            check_block(handling)?;
        }
        if let Some(landing) = block.landing {
            check_local(landing.error_local)?;
            check_local(landing.context_local)?;
        }
        if let Some(inline_id) = block.inline {
            if inline_id.as_usize() >= inline_scope_count {
                return Err(BcuValidationError::InlineScopeOutOfBounds {
                    context: context.to_owned(),
                    id: inline_id.0,
                    len: inline_scope_count,
                });
            }
        }

        for stmt in &block.statements {
            self.check_opt_span(stmt.span, context)?;
            match &stmt.kind {
                StatementKind::Assign { destination, value } => {
                    Self::validate_place(destination, local_count, capture_count, context)?;
                    self.validate_rvalue(value, local_count, capture_count, lambda_count, context)?;
                }
                StatementKind::Drop(place) => {
                    Self::validate_place(place, local_count, capture_count, context)?;
                }
                StatementKind::FreshCell { local, .. } => {
                    check_local(*local)?;
                }
                StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        self.validate_operand(arg, local_count, capture_count, context)?;
                    }
                }
                StatementKind::VirtualFieldStore {
                    iface,
                    receiver,
                    value,
                    ..
                } => {
                    self.check_template_interface(iface, context)?;
                    self.validate_operand(receiver, local_count, capture_count, context)?;
                    self.validate_operand(value, local_count, capture_count, context)?;
                }
                StatementKind::StoreGlobal { global, value } => {
                    self.check_global_id(*global, context)?;
                    self.validate_operand(value, local_count, capture_count, context)?;
                }
                StatementKind::Nop => {}
            }
        }

        if let Some(term) = &block.terminator {
            self.validate_terminator(term, block_count, local_count, capture_count, context)?;
        }

        Ok(())
    }

    fn validate_terminator(
        &self,
        term: &Terminator,
        block_count: usize,
        local_count: usize,
        capture_count: usize,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        let check_block = |id: BlockId| -> Result<(), BcuValidationError> {
            if id.0 < block_count {
                Ok(())
            } else {
                Err(BcuValidationError::BlockOutOfBounds {
                    context: context.to_owned(),
                    id: id.0,
                    len: block_count,
                })
            }
        };

        for succ in term.successors() {
            check_block(succ)?;
        }

        match term {
            Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
            Terminator::Branch { condition, .. } => {
                self.validate_operand(condition, local_count, capture_count, context)?;
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                ..
            } => {
                self.validate_operand(source, local_count, capture_count, context)?;
                self.validate_type_test(test, context)?;
                if destination.0 >= local_count {
                    return Err(BcuValidationError::LocalOutOfBounds {
                        context: context.to_owned(),
                        id: destination.0,
                        len: local_count,
                    });
                }
            }
            Terminator::Switch {
                discriminant,
                arms,
                arm_names,
                ..
            } => {
                self.validate_operand(discriminant, local_count, capture_count, context)?;
                for &(key, _) in arms {
                    if let SwitchKey::Class(class_id) = key {
                        self.check_type_def_id(class_id, context)?;
                    }
                }
                for (key, _) in arm_names {
                    if let SwitchKey::Class(class_id) = *key {
                        self.check_type_def_id(class_id, context)?;
                    }
                }
            }
            Terminator::Call {
                callee,
                args,
                destination,
                ..
            }
            | Terminator::CallValue {
                callee,
                args,
                destination,
                ..
            } => {
                self.validate_operand(callee, local_count, capture_count, context)?;
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, context)?;
                }
                Self::validate_place(destination, local_count, capture_count, context)?;
            }
            Terminator::VirtualCall {
                iface,
                args,
                destination,
                ..
            } => {
                self.check_template_interface(iface, context)?;
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, context)?;
                }
                Self::validate_place(destination, local_count, capture_count, context)?;
            }
            Terminator::Spawn { plan, future, .. } => {
                self.validate_operand(plan, local_count, capture_count, context)?;
                Self::validate_place(future, local_count, capture_count, context)?;
            }
            Terminator::Await {
                future,
                destination,
                ..
            } => {
                Self::validate_place(future, local_count, capture_count, context)?;
                Self::validate_place(destination, local_count, capture_count, context)?;
            }
            Terminator::Throw { value } => {
                self.validate_operand(value, local_count, capture_count, context)?;
            }
            Terminator::Rethrow {
                value,
                context: ctx_op,
            } => {
                self.validate_operand(value, local_count, capture_count, context)?;
                self.validate_operand(ctx_op, local_count, capture_count, context)?;
            }
            Terminator::HeapCall {
                type_args,
                args,
                destination,
                ..
            } => {
                for ta in type_args {
                    self.validate_operand(ta, local_count, capture_count, context)?;
                }
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, context)?;
                }
                Self::validate_place(destination, local_count, capture_count, context)?;
            }
        }
        Ok(())
    }

    fn validate_rvalue(
        &self,
        rvalue: &Rvalue,
        local_count: usize,
        capture_count: usize,
        lambda_count: usize,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match rvalue {
            Rvalue::TraceHookSettings { .. } | Rvalue::Uint8Array(_) | Rvalue::CurrentPackage => {}
            Rvalue::Use(op)
            | Rvalue::Narrow(op)
            | Rvalue::Widen(op)
            | Rvalue::UnaryOp { operand: op, .. }
            | Rvalue::Convert { operand: op, .. }
            | Rvalue::IsTypeTag { operand: op, .. } => {
                self.validate_operand(op, local_count, capture_count, context)?;
            }
            Rvalue::IsOmitted(place)
            | Rvalue::Take(place)
            | Rvalue::Discriminant(place)
            | Rvalue::TypeTag(place)
            | Rvalue::Len(place) => {
                Self::validate_place(place, local_count, capture_count, context)?;
            }
            Rvalue::BinaryOp { left, right, .. } => {
                self.validate_operand(left, local_count, capture_count, context)?;
                self.validate_operand(right, local_count, capture_count, context)?;
            }
            Rvalue::ConcatStrings(parts) => {
                for part in parts {
                    self.validate_operand(part, local_count, capture_count, context)?;
                }
            }
            Rvalue::Array(elem_ty, elems) => {
                self.check_template(elem_ty, context)?;
                for elem in elems {
                    self.validate_operand(elem, local_count, capture_count, context)?;
                }
            }
            Rvalue::Map(key_ty, val_ty, entries) => {
                self.check_template(key_ty, context)?;
                self.check_template(val_ty, context)?;
                for (k, v) in entries {
                    self.validate_operand(k, local_count, capture_count, context)?;
                    self.validate_operand(v, local_count, capture_count, context)?;
                }
            }
            Rvalue::Aggregate { kind, fields } => {
                match kind {
                    crate::mir::AggregateKind::Array => {}
                    crate::mir::AggregateKind::Class {
                        class,
                        type_arg_templates,
                        ..
                    } => {
                        self.check_type_def_id(*class, context)?;
                        for arg in type_arg_templates {
                            self.check_template(arg, context)?;
                        }
                    }
                    crate::mir::AggregateKind::Tuple { element_templates } => {
                        for elem in element_templates {
                            self.check_template(elem, context)?;
                        }
                    }
                }
                for field in fields {
                    self.validate_operand(field, local_count, capture_count, context)?;
                }
            }
            Rvalue::IsType { operand, test } => {
                self.validate_operand(operand, local_count, capture_count, context)?;
                self.validate_type_test(test, context)?;
            }
            Rvalue::SatisfiesBound { ty, bound } => {
                self.validate_operand(ty, local_count, capture_count, context)?;
                self.check_template_interface(bound, context)?;
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => {
                if *lambda_idx >= lambda_count {
                    return Err(BcuValidationError::LambdaOutOfBounds {
                        context: context.to_owned(),
                        index: *lambda_idx,
                        len: lambda_count,
                    });
                }
                for cap in captures {
                    self.validate_operand(cap, local_count, capture_count, context)?;
                }
                for arg in type_arg_templates {
                    self.check_template(arg, context)?;
                }
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                self.check_func_id(*func, context)?;
                self.validate_operand(receiver, local_count, capture_count, context)?;
                if let BoundFrame::Explicit(templates) = frame {
                    for arg in templates {
                        self.check_template(arg, context)?;
                    }
                }
            }
            Rvalue::MakeVirtualBoundMethod {
                iface,
                receiver,
                type_args,
                ..
            } => {
                self.check_template_interface(iface, context)?;
                self.validate_operand(receiver, local_count, capture_count, context)?;
                for arg in type_args {
                    self.check_template(arg, context)?;
                }
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                type_args,
                ..
            } => {
                self.check_template(self_ty, context)?;
                self.check_template_interface(iface, context)?;
                for arg in type_args {
                    self.validate_operand(arg, local_count, capture_count, context)?;
                }
            }
            Rvalue::VirtualFieldAccess {
                iface, receiver, ..
            } => {
                self.check_template_interface(iface, context)?;
                self.validate_operand(receiver, local_count, capture_count, context)?;
            }
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                self.check_func_id(*func, context)?;
                for arg in type_arg_templates {
                    self.check_template(arg, context)?;
                }
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                self.validate_operand(value, local_count, capture_count, context)?;
                for arg in type_arg_templates {
                    self.check_template(arg, context)?;
                }
            }
            Rvalue::LoadType {
                template,
                scoped_ty,
            } => {
                self.check_template(template, context)?;
                if let Some(ty) = scoped_ty {
                    self.check_runtime_ty(ty, context)?;
                }
            }
            Rvalue::Heap { args, .. } => {
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, context)?;
                }
            }
        }
        Ok(())
    }

    fn validate_type_test(&self, test: &TypeTest, context: &str) -> Result<(), BcuValidationError> {
        match test {
            TypeTest::Class { class, args } => {
                self.check_type_def_id(*class, context)?;
                for arg in args {
                    self.check_template(arg, context)?;
                }
            }
            TypeTest::Enum(enum_id) => {
                self.check_type_def_id(*enum_id, context)?;
            }
            TypeTest::Template(template) => {
                self.check_template(template, context)?;
            }
        }
        Ok(())
    }

    fn validate_operand(
        &self,
        operand: &Operand,
        local_count: usize,
        capture_count: usize,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                Self::validate_place(place, local_count, capture_count, context)
            }
            Operand::Constant(constant) => self.validate_constant(constant, context),
        }
    }

    fn validate_constant(
        &self,
        constant: &Constant,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match constant {
            Constant::Int(_)
            | Constant::Bigint(_)
            | Constant::Float(_)
            | Constant::String(_)
            | Constant::Bool(_)
            | Constant::Null
            | Constant::OmittedArg => Ok(()),
            Constant::Function(func_id) => {
                self.check_func_id(*func_id, context)?;
                let key = match self.module.funcs.get(*func_id) {
                    Some(TableEntry::Local(local)) => &local.key,
                    Some(TableEntry::Import(key)) => key,
                    None => unreachable!("check_func_id verified bounds"),
                };
                if matches!(key, FuncKey::GlobalInit(_)) {
                    return Err(BcuValidationError::InvalidConstantFuncKind {
                        context: context.to_owned(),
                        message: format!(
                            "Constant::Function(FuncId({})) must not reference a GlobalInit key",
                            func_id.raw()
                        ),
                    });
                }
                Ok(())
            }
            Constant::GlobalInitializer(func_id) => {
                self.check_func_id(*func_id, context)?;
                let key = match self.module.funcs.get(*func_id) {
                    Some(TableEntry::Local(local)) => &local.key,
                    Some(TableEntry::Import(key)) => key,
                    None => unreachable!("check_func_id verified bounds"),
                };
                if !matches!(key, FuncKey::GlobalInit(_)) {
                    return Err(BcuValidationError::InvalidConstantFuncKind {
                        context: context.to_owned(),
                        message: format!(
                            "Constant::GlobalInitializer(FuncId({})) must reference a GlobalInit key",
                            func_id.raw()
                        ),
                    });
                }
                Ok(())
            }
            Constant::GlobalItem(global_id) => self.check_global_id(*global_id, context),
            Constant::GenericFunction { func, type_args } => {
                self.check_func_id(*func, context)?;
                for arg in type_args {
                    self.check_realized_ty(arg, context)?;
                }
                Ok(())
            }
            Constant::EnumVariant { enum_ref, .. } => self.check_type_def_id(*enum_ref, context),
        }
    }

    fn validate_place(
        place: &Place,
        local_count: usize,
        capture_count: usize,
        context: &str,
    ) -> Result<(), BcuValidationError> {
        match place {
            Place::Local(local) => {
                if local.0 >= local_count {
                    return Err(BcuValidationError::LocalOutOfBounds {
                        context: context.to_owned(),
                        id: local.0,
                        len: local_count,
                    });
                }
            }
            Place::Field { base, .. } => {
                Self::validate_place(base, local_count, capture_count, context)?;
            }
            Place::Index { base, index, .. } => {
                Self::validate_place(base, local_count, capture_count, context)?;
                if index.0 >= local_count {
                    return Err(BcuValidationError::LocalOutOfBounds {
                        context: context.to_owned(),
                        id: index.0,
                        len: local_count,
                    });
                }
            }
            Place::Capture(idx) => {
                if *idx >= capture_count {
                    return Err(BcuValidationError::CaptureOutOfBounds {
                        context: context.to_owned(),
                        index: *idx,
                        len: capture_count,
                    });
                }
            }
            Place::Deref(CellId::Local(local)) => {
                if local.0 >= local_count {
                    return Err(BcuValidationError::LocalOutOfBounds {
                        context: context.to_owned(),
                        id: local.0,
                        len: local_count,
                    });
                }
            }
            Place::Deref(CellId::Capture(idx)) => {
                if *idx >= capture_count {
                    return Err(BcuValidationError::CaptureOutOfBounds {
                        context: context.to_owned(),
                        index: *idx,
                        len: capture_count,
                    });
                }
            }
        }
        Ok(())
    }
}
