use baml_base::Name;
use baml_linker_types::Digest;
use bex_vm_types::DeclPath;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    UnresolvedImport {
        importer: Name,
        package: Name,
        path: Box<DeclPath>,
    },
    UnknownDependency { package: Name, edge: Name },
    InterfaceMismatch {
        package: Name,
        edge: Name,
        expected: Digest,
        found: Digest,
    },
    MissingInterface { package: Name, edge: Name },
    DuplicateExport { package: Name, path: Box<DeclPath> },
    DuplicateEdge { package: Name, edge: Name },
    DuplicateLanguagePackage {
        package: Name,
        language: baml_base::LangPackage,
    },
    InitCycle { package: Name, other: Name },
    MissingLanguagePackage {
        package: Name,
        language: baml_base::LangPackage,
    },
    InvalidUnit(String),
}

impl LinkError {
    pub(super) fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidUnit(message.into())
    }
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnresolvedImport {
                importer,
                package,
                path,
            } => {
                write!(
                    f,
                    "unresolved import: package `{importer}` imports {path}, which package \
                     `{package}` does not export"
                )
            }
            Self::UnknownDependency { package, edge } => {
                write!(f, "package `{package}` depends on unknown edge `{edge}`")
            }
            Self::InterfaceMismatch {
                package,
                edge,
                expected,
                found,
            } => write!(
                f,
                "package `{package}` was compiled against an interface of `{edge}` with digest \
                 {} but is linked against one with digest {}",
                hex(expected),
                hex(found)
            ),
            Self::MissingInterface { package, edge } => write!(
                f,
                "package `{package}` depends on `{edge}`, whose package carries no interface \
                 payload to verify against"
            ),
            Self::DuplicateExport { package, path } => {
                write!(f, "package `{package}` exports {path} twice")
            }
            Self::DuplicateEdge { package, edge } => {
                write!(f, "package `{package}` reaches two packages as `{edge}`")
            }
            Self::DuplicateLanguagePackage { package, language } => write!(
                f,
                "package `{package}` is a second `{}` language package",
                language.manifest_name()
            ),
            Self::InitCycle { package, other } => write!(
                f,
                "packages `{package}` and `{other}` reach each other and both have `let`s, so \
                 neither can initialize first"
            ),
            Self::MissingLanguagePackage { package, language } => write!(
                f,
                "package `{package}` depends on the language package `{}`, which the link set \
                 does not hold",
                language.manifest_name()
            ),
            Self::InvalidUnit(message) => write!(f, "invalid unit: {message}"),
        }
    }
}

impl std::error::Error for LinkError {}

fn hex(digest: &Digest) -> String {
    use std::fmt::Write as _;
    digest
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}
