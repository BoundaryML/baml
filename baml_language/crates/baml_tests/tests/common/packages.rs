//! Builds multi-package test projects.

use std::path::Path;

use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
use baml_db::{ProjectDatabase, SourceRootSpec};

/// Adds package `name`, holding the single file `file_name`, under `/pkgs`.
pub fn add_pkg(
    db: &mut ProjectDatabase,
    name: &str,
    kind: SourceRootKind,
    deps: Vec<(&str, SourceRoot)>,
    file_name: &str,
    source: &str,
) -> SourceRoot {
    let dir = Path::new("/pkgs").join(name);
    let root = db
        .add_source_root(
            SourceRootSpec::new(&dir, kind)
                .named(Name::new(name))
                .depending_on(
                    deps.into_iter()
                        .map(|(n, r)| Dependency {
                            name: Name::new(n),
                            root: r,
                        })
                        .collect(),
                ),
        )
        .expect("add_source_root");
    db.add_or_update_file_in(root, &dir.join(file_name), source)
        .expect("add_or_update_file_in");
    root
}
