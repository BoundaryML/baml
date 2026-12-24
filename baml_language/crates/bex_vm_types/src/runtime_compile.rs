//! Compiler-neutral values crossing the runtime compilation seam.
//!
//! These types deliberately live below both `bex_engine` and `baml_project`:
//! the engine owns only an injected compiler trait object, while the concrete
//! compiler implementation is assembled in `bex_project`.

use baml_base::LangPackage;
use baml_type::{Interface, Name, Ty};
use indexmap::IndexMap;

use crate::types::LocalName;

/// How a projected surface names a declaration: from the mount's own
/// viewpoint, by what reaches it — never by a label. A mount's own
/// declaration by its path; a declaration of another mount through the edge
/// of [`RuntimePackageMount::edges`] that reaches its owner; a standard
/// library declaration by its language package, by identity — the prelude
/// never crosses the seam as a mount edge, and the consumer's blob binds it
/// by a prelude entry of its own dependency table.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MountHead {
    Own(LocalName),
    Edge {
        edge: Name,
        path: LocalName,
    },
    Prelude {
        package: LangPackage,
        path: LocalName,
    },
}

/// Compiler-neutral structural projection of one runtime class declaration
/// of a package that had no compile: its row, keyed by the bare item name it
/// is exported under. Field types are spelled from the package's viewpoint
/// ([`MountHead`]).
#[derive(Clone, Debug)]
pub struct RuntimeMountedClass {
    pub name: Name,
    pub docstring: Option<String>,
    pub fields: Vec<(Name, Ty<MountHead>, RuntimeMountedFieldAttrs)>,
}

#[derive(Clone, Debug)]
pub struct RuntimeMountedEnum {
    pub name: Name,
    pub docstring: Option<String>,
    pub variants: Vec<(Name, RuntimeMountedVariantAttrs)>,
}

#[derive(Clone, Debug, Default)]
pub struct RuntimeMountedFieldAttrs {
    pub alias: Option<String>,
    pub description: Option<String>,
    pub docstring: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RuntimeMountedVariantAttrs {
    pub docstring: Option<String>,
    pub json_rename: Option<String>,
}

/// A type alias a package that had no compile declares: a `with_types` name
/// given a type that is not a bare nominal.
#[derive(Clone, Debug)]
pub struct RuntimeMountedAlias {
    pub name: LocalName,
    pub ty: Ty<MountHead>,
}

/// A declaration of another package that a package exports under a name of
/// its own — Rust's `pub use other::Decl as Name`. `of` names the defining
/// declaration through the package's edges ([`MountHead`]).
#[derive(Clone, Debug)]
pub struct RuntimeReExport {
    pub name: LocalName,
    pub of: MountHead,
    pub kind: RuntimeReExportKind,
}

/// What kind of declaration a re-export names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeReExportKind {
    Class,
    Enum,
    Interface,
    TypeAlias,
}

/// One impl rule of a package that had no compile (a witness a minted class
/// carries), spelled from the package's viewpoint: the interface with its
/// arguments and associated bindings, the implementing type, and the
/// `(field, class field)` links the implementation is read through.
#[derive(Clone, Debug)]
pub struct RuntimeMountedImpl {
    pub interface: Interface<MountHead>,
    pub for_ty: Ty<MountHead>,
    pub field_links: Vec<(Name, Name)>,
}

/// The exports of a mount that had no compile — a `with_types` view, or an
/// anonymous declaration a view exports, a root of one row — projected from
/// what it holds. Every head is a [`MountHead`]: the package's own
/// declarations by path, the prelude by language package, and any other
/// package's declaration through the edge of [`RuntimePackageMount::edges`]
/// that reaches its owner. Every export of a
/// [`ReExported`](crate::types::EdgeKind::ReExported) edge's target is an
/// export of the package too; the compiler adds those from the target's
/// interface.
#[derive(Clone, Debug)]
pub struct RuntimeProjectedSurface {
    /// The tag of the view or anonymous declaration projected here. It goes
    /// into the interface, so the digest a consumer records for this mount is
    /// the same in every later compile, whatever alias mounts it there.
    pub identity: baml_type::typetag::TypeTag,
    pub classes: Vec<RuntimeMountedClass>,
    pub enums: Vec<RuntimeMountedEnum>,
    pub aliases: Vec<RuntimeMountedAlias>,
    pub reexports: Vec<RuntimeReExport>,
    pub impls: Vec<RuntimeMountedImpl>,
}

/// How a mounted package's exports reach the compiler.
#[derive(Clone, Debug)]
pub enum RuntimeMountSurface {
    /// The versioned `PackageInterface` artifact the package's compile
    /// exported.
    Compiled(Vec<u8>),
    /// The package had no compile; its exports are projected from its
    /// tables.
    Projected(RuntimeProjectedSurface),
}

/// The identity of a mounted object across the compile seam — a package, or
/// a declaration belonging to no package that a view exports: an opaque
/// token minted from the object's address, valid for the request that
/// carries it (the request pins its packages). Two aliases naming one
/// package object carry one identity, and two views exporting one anonymous
/// declaration name one identity, so the compile world mounts one root for
/// each, never two look-alikes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RuntimePackageIdentity(usize);

impl RuntimePackageIdentity {
    /// The identity of the package or declaration object at `ptr`.
    pub fn of(ptr: crate::HeapPtr) -> Self {
        Self(ptr.as_ptr() as usize)
    }

    /// A distinct identity for tests that hold no runtime object.
    pub fn synthetic(token: usize) -> Self {
        Self(token)
    }
}

/// One edge of a mount, by the identity of the package or anonymous
/// declaration it reaches. The prelude never crosses the seam: every package
/// reaches it under its fixed names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeMountEdge {
    pub target: RuntimePackageIdentity,
    pub kind: crate::types::EdgeKind,
}

/// One mount of a compile request, by identity — a package, or an anonymous
/// declaration a view exports (a root of one row): its edges to the other
/// mounts of the request, and how its exports reach the compiler.
#[derive(Clone, Debug)]
pub struct RuntimePackageMount {
    pub edges: IndexMap<Name, RuntimeMountEdge>,
    pub surface: RuntimeMountSurface,
}

/// Each declaration of a package's source, as the tokens that mean something:
/// comments and formatting removed. Keyed by kind and name (`fn ns.f`,
/// `method C.m`, `implmethod I for T.m`, `class C`), and compared to decide
/// what a hot swap patch changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeclFingerprints {
    pub decls: std::collections::BTreeMap<String, String>,
    /// The names each declaration refers to, by key: identifiers outside
    /// literal text, `${...}` interpolations included.
    pub refs: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

/// One isolated `reflect.Package.compile` request.
#[derive(Clone, Debug, Default)]
pub struct RuntimeCompileRequest {
    /// Project-root-relative submitted paths and their source text.
    pub files: IndexMap<String, String>,
    /// Every package the compile can reach, by identity: the packages
    /// mounted under an alias and, transitively, every package their edges
    /// reach — a consumer names a re-exported declaration by the package it
    /// is defined in.
    pub packages: IndexMap<RuntimePackageIdentity, RuntimePackageMount>,
    /// The compile's own edges: each alias to the package it mounts.
    pub aliases: IndexMap<String, RuntimePackageIdentity>,
    /// Describe the compile as a build (BEP-088), for an engine that reports
    /// builds to BCS. `None` skips formatting and hashing the source.
    pub record_build: Option<RecordBuild>,
}

/// How a runtime compile describes itself as a build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordBuild {
    /// Keep the source text with the build; without it only its hash.
    pub upload_source: bool,
}

/// Severity retained from the compiler diagnostic stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeDiagnosticSeverity {
    Error,
    Warning,
    Info,
}

/// Compiler phase retained from the structured compiler diagnostic stream.
///
/// Runtime-generated diagnostics (linking, mounting, and
/// similar host-side failures) have no compiler phase and therefore carry no
/// [`RuntimeDiagnosticDetails`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeDiagnosticPhase {
    Parse,
    Hir,
    Validation,
    Type,
}

/// Semantic category attached to a byte range inside diagnostic text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeDiagnosticHighlightKind {
    IdentifierType,
    IdentifierFunction,
    IdentifierField,
    IdentifierVariable,
    IdentifierEnumVariant,
    IdentifierAttribute,
    TypeExpression,
    Code,
}

/// A byte range inside a diagnostic message or annotation label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticHighlight {
    pub start: u32,
    pub end: u32,
    pub kind: RuntimeDiagnosticHighlightKind,
}

/// A byte range in one of the paths submitted to the compile call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSourceSpan {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

/// One primary or secondary source annotation on a compiler diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticAnnotation {
    pub span: RuntimeSourceSpan,
    pub message: Option<String>,
    pub message_highlights: Vec<RuntimeDiagnosticHighlight>,
    pub is_primary: bool,
}

/// One related source location attached to a compiler diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticRelatedInfo {
    pub span: RuntimeSourceSpan,
    pub message: String,
    pub message_highlights: Vec<RuntimeDiagnosticHighlight>,
    pub file_path: Option<String>,
}

/// Compiler-only diagnostic detail retained while the transient compiler DB
/// is alive. The legacy flattened `message` and primary `span` remain directly
/// on [`RuntimeCompileDiagnostic`] for compatibility with existing consumers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticDetails {
    pub headline: String,
    pub primary_label: Option<String>,
    pub phase: RuntimeDiagnosticPhase,
    pub message_highlights: Vec<RuntimeDiagnosticHighlight>,
    pub annotations: Vec<RuntimeDiagnosticAnnotation>,
    pub related_info: Vec<RuntimeDiagnosticRelatedInfo>,
}

/// Stable diagnostic data safe to retain after the transient compiler DB drops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeCompileDiagnostic {
    pub code: String,
    pub message: String,
    pub severity: RuntimeDiagnosticSeverity,
    pub span: Option<RuntimeSourceSpan>,
    pub details: Option<Box<RuntimeDiagnosticDetails>>,
}
