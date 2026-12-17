//! Core public data structures and error types for [`crate`].

use std::ops::Range;

use baml_base::{LangPackage, Name};
use baml_bcu::{
    BcuFileId, BcuMeta, BcuModule, BcuValidationError, FuncId, GlobalId, LocalFunc, LocalGlobal,
    LocalTypeDef, TypeDefId, WellKnownType, mir::ImplRule,
};
use baml_type::wire::Digest;

/// Dense package ordinal within a link input slice and its resulting
/// [`LinkedMirProgram`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageIdx(pub u32);

impl PackageIdx {
    /// Construct a package index from a raw `u32`.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Construct a package index from a `usize`, panicking if it exceeds `u32::MAX`.
    pub(crate) fn of(index: usize) -> Self {
        Self(u32::try_from(index).expect("package count fits u32"))
    }

    /// Raw `u32` package ordinal.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Package ordinal as a `usize` for slice indexing.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Whether a package is a built-in language prelude package or an ordinary
/// user/library package.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PackageKind {
    Language(LangPackage),
    Ordinary,
}

/// One directed dependency edge from a package's viewpoint to another package
/// in the link set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageEdge {
    pub name: Name,
    pub target: PackageIdx,
}

/// One input package handed to [`crate::link`].
#[derive(Clone, Debug)]
pub struct MirPackageInput<'a> {
    pub display_name: Name,
    pub kind: PackageKind,
    pub edges: Vec<PackageEdge>,
    /// Keeps the symbols of this package apart from those of another one with
    /// the same interface.
    pub symbol_suffix: Option<String>,
    pub meta: &'a BcuMeta,
    pub module: &'a BcuModule,
}

/// Per-package metadata and global ID ranges inside a [`LinkedMirProgram`].
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedPackage {
    pub idx: PackageIdx,
    pub display_name: Name,
    pub kind: PackageKind,
    pub edges: Vec<PackageEdge>,
    /// As in [`MirPackageInput`].
    pub symbol_suffix: Option<String>,
    pub meta_digest: Digest,
    pub module_digest: Digest,
    pub meta: BcuMeta,
    pub file_range: Range<u32>,
    pub type_def_range: Range<u32>,
    pub global_range: Range<u32>,
    pub func_range: Range<u32>,
    pub global_init_order: Vec<(FuncId, GlobalId)>,
    pub init_func: Option<FuncId>,
    pub test_init: Option<FuncId>,
}

/// One source file in a [`LinkedMirProgram`], pairing its owning package,
/// package-relative display path, and line-start byte offsets for exact
/// Salsa-free stack-trace line attribution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedFile {
    pub package: PackageIdx,
    pub path: String,
    pub line_starts: Vec<u32>,
}

/// A fully linked, global-ID-addressed MIR program across all packages in the
/// link set.
///
/// Every [`BcuFileId`], [`TypeDefId`], [`GlobalId`], and [`FuncId`] anywhere in
/// `LinkedMirProgram` indexes directly into its corresponding global table
/// (`files`, `type_defs`, `globals`, `funcs`) with zero local/import split.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedMirProgram {
    pub packages: Vec<LinkedPackage>,
    pub init_order: Vec<PackageIdx>,
    pub root_package: PackageIdx,
    pub files: Vec<LinkedFile>,
    pub type_defs: Vec<(PackageIdx, LocalTypeDef)>,
    pub globals: Vec<(PackageIdx, LocalGlobal)>,
    pub funcs: Vec<(PackageIdx, LocalFunc)>,
    pub impl_rules: Vec<(PackageIdx, ImplRule)>,
    /// Relocated global [`TypeDefId`]s for well-known `baml.*` builtin types
    /// carried from `BcuModule::well_known_types`.
    pub well_known_types: Vec<(WellKnownType, TypeDefId)>,
}

impl LinkedMirProgram {
    /// Look up a [`LinkedPackage`] by its [`PackageIdx`].
    pub fn package(&self, idx: PackageIdx) -> &LinkedPackage {
        &self.packages[idx.as_usize()]
    }

    /// Look up a global function definition paired with its owning package.
    pub fn func(&self, id: FuncId) -> &(PackageIdx, LocalFunc) {
        &self.funcs[id.as_usize()]
    }

    /// Look up a global type definition paired with its owning package.
    pub fn type_def(&self, id: TypeDefId) -> &(PackageIdx, LocalTypeDef) {
        &self.type_defs[id.as_usize()]
    }

    /// Look up a global variable definition paired with its owning package.
    pub fn global(&self, id: GlobalId) -> &(PackageIdx, LocalGlobal) {
        &self.globals[id.as_usize()]
    }

    /// Look up a source file entry by its global [`BcuFileId`].
    pub fn file(&self, id: BcuFileId) -> &LinkedFile {
        &self.files[id.as_usize()]
    }

    /// Validate all structural invariants of this linked MIR program.
    pub fn validate(&self) -> Result<(), MirLinkError> {
        crate::validate::validate_program(self)
    }
}

/// Errors produced while validating, binding, ordering, or relocating
/// [`BcuModule`]s into a [`LinkedMirProgram`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MirLinkError {
    #[error("package `{package}` has invalid BCU module: {source}")]
    InvalidModule {
        package: Name,
        #[source]
        source: BcuValidationError,
    },

    #[error(
        "package `{package}` BCU meta_digest mismatch (expected {expected:02x?}, actual {actual:02x?})"
    )]
    MetaDigestMismatch {
        package: Name,
        expected: Digest,
        actual: Digest,
    },

    #[error(
        "package `{package}` dependency `{edge}` digest mismatch (expected {expected:02x?}, actual {actual:02x?})"
    )]
    DependencyDigestMismatch {
        package: Name,
        edge: Name,
        expected: Digest,
        actual: Digest,
    },

    #[error("package `{package}` has no dependency edge named `{edge}`")]
    UnknownDependency { package: Name, edge: Name },

    #[error("package `{package}` requires missing language package `{language:?}`")]
    MissingLanguagePackage {
        package: Name,
        language: LangPackage,
    },

    #[error(
        "package `{package}` transitive dependency slot {slot} with digest {digest:02x?} not found in reachable dependency closure"
    )]
    MissingTransitiveDependency {
        package: Name,
        slot: u32,
        digest: Digest,
    },

    #[error(
        "package `{package}` transitive dependency slot {slot} with digest {digest:02x?} is ambiguous across multiple reachable packages"
    )]
    AmbiguousTransitiveDependency {
        package: Name,
        slot: u32,
        digest: Digest,
    },

    #[error("package initialization cycle involving {packages:?}")]
    InitCycle { packages: Vec<Name> },

    #[error(
        "package `{package}` failed to resolve type import `{path}` from package `{target_pkg}`"
    )]
    UnresolvedTypeImport {
        package: Name,
        target_pkg: Name,
        path: String,
    },

    #[error(
        "package `{package}` failed to resolve global import `{path}` from package `{target_pkg}`"
    )]
    UnresolvedGlobalImport {
        package: Name,
        target_pkg: Name,
        path: String,
    },

    #[error("package `{package}` failed to resolve function import: {detail}")]
    UnresolvedFuncImport { package: Name, detail: String },

    #[error("package `{package}` has duplicate {kind} export: {detail}")]
    DuplicateExport {
        package: Name,
        kind: &'static str,
        detail: String,
    },

    #[error("root package index {index} is out of bounds for {count} package(s)")]
    InvalidRootPackage { index: u32, count: usize },

    #[error("linked MIR validation failed: {0}")]
    ValidationFailed(String),

    #[error("linked MIR validation failed: {0}")]
    InvalidProgram(BcuValidationError),
}
