//! Package/namespace resolution for a source file.
//!
//! A file's package is its [`baml_base::SourceRoot`] (the root IS the
//! package); its namespace is named by the folders between the root's source
//! folder and the file ([`baml_base::namespace`]).

use baml_base::{Name, SourceFile, SourceRoot};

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

/// `file`'s path relative to its root: the spelling its test initializer's name
/// and its unit's `source_file` are derived from, so neither carries the
/// checkout's location — the same package compiles to the same bytes wherever
/// it lives. A file is under its root (the database
/// picks a path's root by prefix); the one other shape is a path that is
/// already relative, which the test harness adds to a root spelled `.`.
pub fn root_relative_path(db: &dyn crate::Db, file: SourceFile) -> std::path::PathBuf {
    let path = file.path(db);
    let root_path = file.source_root(db).path(db);
    match path.strip_prefix(root_path.as_path()) {
        Ok(relative) => relative.to_path_buf(),
        Err(_) => {
            debug_assert!(
                path.is_relative(),
                "`{}` is not under its root `{}`",
                path.display(),
                root_path.display()
            );
            path
        }
    }
}

/// `file`'s path relative to the folder its package's sources are in: the
/// spelling its namespace path is derived from. A file beside that folder,
/// which only an editor has open, keeps its root-relative path.
pub fn source_relative_path(db: &dyn crate::Db, file: SourceFile) -> std::path::PathBuf {
    let relative = root_relative_path(db, file);
    let relative = relative.strip_prefix(".").unwrap_or(&relative);
    match relative.strip_prefix(file.source_root(db).src(db)) {
        Ok(inner) => inner.to_path_buf(),
        Err(_) => relative.to_path_buf(),
    }
}

/// Determine which package a file belongs to.
///
/// Salsa-tracked (keyed on `file`) so the path parsing — `strip_prefix`,
/// component iteration, and the `Vec<Name>` allocation — runs once per file
/// instead of on every call. This is called from ~100 sites across every
/// compiler phase (often in per-class/per-function loops), so memoizing it
/// removes a pervasive, repeated path-parsing cost.
///
/// Reads only the file's `source_root` field and the root's `path` and `src`:
/// adding or removing an unrelated root never invalidates a file's package
/// identity.
#[salsa::tracked(returns(clone))]
pub fn file_package(db: &dyn crate::Db, file: SourceFile) -> PackageInfo {
    let root = file.source_root(db);
    let relative = source_relative_path(db, file);
    PackageInfo {
        root,
        namespace_path: baml_base::namespace::namespace_path(&relative),
    }
}
