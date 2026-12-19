use baml_base::LangPackage;
use baml_type::{Interface, Name, Ty};
use indexmap::IndexMap;

use crate::types::LocalName;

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
}

#[derive(Clone, Debug)]
pub struct RuntimeMountedAlias {
    pub name: LocalName,
    pub ty: Ty<MountHead>,
}

#[derive(Clone, Debug)]
pub struct RuntimeReExport {
    pub name: LocalName,
    pub of: MountHead,
    pub kind: RuntimeReExportKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeReExportKind {
    Class,
    Enum,
    Interface,
    TypeAlias,
}

#[derive(Clone, Debug)]
pub struct RuntimeMountedImpl {
    pub interface: Interface<MountHead>,
    pub for_ty: Ty<MountHead>,
    pub field_links: Vec<(Name, Name)>,
}

#[derive(Clone, Debug)]
pub struct RuntimeProjectedSurface {
    pub identity: baml_type::typetag::TypeTag,
    pub classes: Vec<RuntimeMountedClass>,
    pub enums: Vec<RuntimeMountedEnum>,
    pub aliases: Vec<RuntimeMountedAlias>,
    pub reexports: Vec<RuntimeReExport>,
    pub impls: Vec<RuntimeMountedImpl>,
}

#[derive(Clone, Debug)]
pub enum RuntimeMountSurface {
    Compiled(Vec<u8>),
    Projected(RuntimeProjectedSurface),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RuntimePackageIdentity(usize);

impl RuntimePackageIdentity {
    pub fn of(ptr: crate::HeapPtr) -> Self {
        Self(ptr.as_ptr() as usize)
    }

    pub fn synthetic(token: usize) -> Self {
        Self(token)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeMountEdge {
    pub target: RuntimePackageIdentity,
    pub kind: crate::types::EdgeKind,
}

#[derive(Clone, Debug)]
pub struct RuntimePackageMount {
    pub edges: IndexMap<Name, RuntimeMountEdge>,
    pub surface: RuntimeMountSurface,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeclFingerprints {
    pub decls: std::collections::BTreeMap<String, String>,
    pub refs: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct RuntimeCompileRequest {
    pub files: IndexMap<String, String>,
    pub packages: IndexMap<RuntimePackageIdentity, RuntimePackageMount>,
    pub aliases: IndexMap<String, RuntimePackageIdentity>,
    pub record_build: Option<RecordBuild>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordBuild {
    pub upload_source: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeDiagnosticSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeDiagnosticPhase {
    Parse,
    Hir,
    Validation,
    Type,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticHighlight {
    pub start: u32,
    pub end: u32,
    pub kind: RuntimeDiagnosticHighlightKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSourceSpan {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticAnnotation {
    pub span: RuntimeSourceSpan,
    pub message: Option<String>,
    pub message_highlights: Vec<RuntimeDiagnosticHighlight>,
    pub is_primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticRelatedInfo {
    pub span: RuntimeSourceSpan,
    pub message: String,
    pub message_highlights: Vec<RuntimeDiagnosticHighlight>,
    pub file_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDiagnosticDetails {
    pub headline: String,
    pub primary_label: Option<String>,
    pub phase: RuntimeDiagnosticPhase,
    pub message_highlights: Vec<RuntimeDiagnosticHighlight>,
    pub annotations: Vec<RuntimeDiagnosticAnnotation>,
    pub related_info: Vec<RuntimeDiagnosticRelatedInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeCompileDiagnostic {
    pub code: String,
    pub message: String,
    pub severity: RuntimeDiagnosticSeverity,
    pub span: Option<RuntimeSourceSpan>,
    pub details: Option<Box<RuntimeDiagnosticDetails>>,
}
