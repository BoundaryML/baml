use baml_base::{Name, SourceFile, SourceRoot, SourceRootKind};

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct PackageInfo {
    pub root: SourceRoot,
    pub namespace_path: Vec<Name>,
}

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

#[salsa::tracked(returns(clone))]
pub fn file_package(db: &dyn crate::Db, file: SourceFile) -> PackageInfo {
    PackageInfo {
        root: file.source_root(db),
        namespace_path: baml_base::namespace::namespace_path(file.path(db).as_path()),
    }
}
