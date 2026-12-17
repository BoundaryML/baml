//! Package/namespace resolution for a source file.
//!
//! A file's package is its [`baml_base::SourceRoot`] (the root IS the
//! package); its namespace is named by the folders in its path within the
//! package ([`baml_base::namespace`]).

use baml_base::{Name, SourceFile, SourceRoot, SourceRootKind};

/// Package/namespace info for a file.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct PackageInfo {
    /// The package the file belongs to. Lets consumers ask `root.kind(db)`
    /// instead of sniffing path prefixes.
    pub root: SourceRoot,
    /// Namespace path within the package.
    /// e.g., `["llm"]` for `<builtin>/baml/llm/llm.baml` or `llm/client.baml`.
    pub namespace_path: Vec<Name>,
}

/// How artifacts and what they print spell `file`: its path within its
/// package, behind `<builtin>/<package>/` for a file of the language's.
///
/// The prefix is a wire contract: the traceback filter reads it
/// (`bex_vm_types::errors::BUILTIN_SOURCE_PREFIX`).
pub fn artifact_source_path(db: &dyn crate::Db, file: SourceFile) -> String {
    let root = file.source_root(db);
    let path = file.path(db);
    match root.kind(db) {
        SourceRootKind::Workspace | SourceRootKind::Dependency | SourceRootKind::Dynamic => {
            path.to_string()
        }
        SourceRootKind::Stdlib => {
            let package = root
                .self_name(db)
                .unwrap_or_else(|| unreachable!("a language package has a name"));
            format!("<builtin>/{package}/{path}")
        }
    }
}

/// Determine which package a file belongs to.
///
/// Salsa-tracked (keyed on `file`) so the path parsing and the `Vec<Name>`
/// allocation run once per file instead of on every call. This is called from
/// ~100 sites across every compiler phase (often in per-class/per-function
/// loops), so memoizing it removes a pervasive, repeated path-parsing cost.
///
/// Reads only the file's `source_root` and `path` fields: adding or removing
/// an unrelated root never invalidates a file's package identity.
#[salsa::tracked(returns(clone))]
pub fn file_package(db: &dyn crate::Db, file: SourceFile) -> PackageInfo {
    PackageInfo {
        root: file.source_root(db),
        namespace_path: baml_base::namespace::namespace_path(file.path(db).as_path()),
    }
}
