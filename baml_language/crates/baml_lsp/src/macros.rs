//! Diagnostics of packages that use macros or `comptime` code, which run in the
//! same way.
//!
//! The database of the owner has the texts of the editor, so the macros in it
//! are not run. A diagnostics pass over a root that uses macros copies what the
//! root needs to a database of its own, runs the macros there, and checks that.
//!
//! A macro is a program that can take seconds. The copy lets go of the snapshot
//! before it runs, since a snapshot makes the owner wait with every edit.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use baml_base::{Dependency, Name, PackageClaim, SourceRoot, SourceRootKind};
use baml_db::{ProjectDatabase, SourceRootSpec};

use crate::{
    diagnostics,
    error::LspError,
    snapshot::Snapshot,
    state::{DiagnosticCandidate, SourceRevision},
};

/// Runs the macros of every package in a database, as the host does it.
pub type MacroExpander = Arc<dyn Fn(&mut ProjectDatabase) + Send + Sync>;

/// A root of the owner's database, with what it needs from others.
#[derive(Debug)]
pub struct ProjectCopy {
    root: SourceRoot,
    revision: SourceRevision,
    /// Each after those it depends on, so `root` is the last.
    packages: Vec<PackageCopy>,
}

#[derive(Debug)]
struct PackageCopy {
    path: PathBuf,
    kind: SourceRootKind,
    self_name: Option<Name>,
    interface: Option<Vec<u8>>,
    claim: PackageClaim,
    /// What it calls the packages at these places in the list.
    dependencies: Vec<(Name, usize)>,
    files: Vec<(PathBuf, String)>,
}

impl ProjectCopy {
    /// A copy of `root`, or `None` when neither it nor a dependency uses or
    /// declares a macro or has `comptime` code.
    pub fn of(snap: &Snapshot, root: SourceRoot) -> Option<Self> {
        let db = snap.db();
        let mut copy = Self {
            root,
            revision: snap.revision(),
            packages: Vec::new(),
        };
        copy.add(db, root, &mut HashMap::new());
        let uses_macros =
            copy.packages
                .iter()
                .flat_map(|package| &package.files)
                .any(|(_, text)| {
                    ["#[", "macro", "comptime", "reflect.field", "reflect.build"]
                        .iter()
                        .any(|word| text.contains(word))
                });
        uses_macros.then_some(copy)
    }

    /// Adds `root` after its dependencies and returns where it is. `None` is for
    /// a root that depends on itself.
    fn add(
        &mut self,
        db: &ProjectDatabase,
        root: SourceRoot,
        places: &mut HashMap<SourceRoot, Option<usize>>,
    ) -> Option<usize> {
        if let Some(place) = places.get(&root) {
            return *place;
        }
        places.insert(root, None);
        let dependencies = root
            .dependencies(db)
            .iter()
            // The database adds the standard library by itself.
            .filter(|edge| edge.root.kind(db) != SourceRootKind::Stdlib)
            .filter_map(|edge| Some((edge.name.clone(), self.add(db, edge.root, places)?)))
            .collect();
        self.packages.push(PackageCopy {
            path: db.root_directory(root).to_path_buf(),
            kind: root.kind(db),
            self_name: root.self_name(db),
            interface: root.interface(db).clone(),
            claim: root.claim(db),
            dependencies,
            files: db
                .root_files(root)
                .into_iter()
                .map(|file| (db.file_location(file).to_path_buf(), file.text(db).clone()))
                .collect(),
        });
        let place = self.packages.len() - 1;
        places.insert(root, Some(place));
        Some(place)
    }

    /// Runs the macros and checks the result.
    pub fn check(self, expand: &MacroExpander) -> Result<DiagnosticCandidate, LspError> {
        let failed = |error: String| LspError::Internal(format!("cannot copy a project: {error}"));
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let mut roots: Vec<SourceRoot> = Vec::with_capacity(self.packages.len());
        for package in self.packages {
            let root = db
                .add_source_root(SourceRootSpec {
                    path: package.path,
                    kind: package.kind,
                    self_name: package.self_name,
                    interface: package.interface,
                    dependencies: package
                        .dependencies
                        .into_iter()
                        .map(|(name, place)| Dependency {
                            name,
                            root: roots[place],
                        })
                        .collect(),
                    claim: package.claim,
                })
                .map_err(|error| failed(error.to_string()))?;
            let files = package
                .files
                .iter()
                .map(|(path, text)| (path.as_path(), text.as_str()));
            db.set_root_files(root, files)
                .map_err(|error| failed(error.to_string()))?;
            roots.push(root);
        }
        expand(&mut db);
        let copied = roots
            .last()
            .copied()
            .unwrap_or_else(|| unreachable!("a copy has at least its root"));
        let mut candidate = diagnostics::collect_candidate(&db, self.revision, copied);
        candidate.root = self.root;
        Ok(candidate)
    }
}
