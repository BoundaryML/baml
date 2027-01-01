//! Diagnostics of packages that use macros.
//!
//! The database of the owner has the texts of the editor, so the macros in it
//! are not run. A diagnostics pass over a root that uses macros copies what the
//! root needs to a database of its own, runs the macros there, and checks that.
//!
//! A macro is a program that can take seconds. The copy lets go of the snapshot
//! before it runs, since a snapshot makes the owner wait with every edit.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use baml_base::{Dependency, SourceRoot, SourceRootKind};
use baml_db::{ProjectDatabase, SourceRootSpec};

use crate::{
    diagnostics,
    error::LspError,
    snapshot::Snapshot,
    state::{DiagnosticCandidate, SourceRevision},
};

/// Runs the macros of every package in a database, as the host does it.
/// It stops soon after the flag is set.
pub type MacroExpander = Arc<dyn Fn(&mut ProjectDatabase, &AtomicBool) + Send + Sync>;

/// A diagnostics pass, which is of no use once this is dropped: its root was
/// edited or removed, or the server ends. A macro can run forever, so the pass has
/// to be told.
#[derive(Debug, Default)]
pub(crate) struct CancelOnDrop(Arc<AtomicBool>);

impl CancelOnDrop {
    pub(crate) fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A root of the owner's database, with what it needs from others.
#[derive(Debug)]
pub(crate) struct ProjectCopy {
    root: SourceRoot,
    revision: SourceRevision,
    /// Each after those it depends on, so `root` is the last.
    packages: Vec<PackageCopy>,
}

#[derive(Debug)]
struct PackageCopy {
    /// The package in the owner's database, like those that `spec` depends on.
    root: SourceRoot,
    spec: SourceRootSpec,
    files: Vec<(PathBuf, String)>,
}

impl ProjectCopy {
    /// A copy of `root`, or `None` when neither it nor a dependency uses or
    /// declares a macro.
    pub(crate) fn of(snap: &Snapshot, root: SourceRoot) -> Option<Self> {
        let mut copy = Self {
            root,
            revision: snap.revision(),
            packages: Vec::new(),
        };
        copy.add(snap.db(), root, &mut HashSet::new());
        let uses_macros = (copy.packages.iter())
            .flat_map(|package| &package.files)
            .any(|(_, text)| baml_base::may_use_macros(text));
        uses_macros.then_some(copy)
    }

    /// Adds `root` after its dependencies, unless it is one of `seen`.
    fn add(&mut self, db: &ProjectDatabase, root: SourceRoot, seen: &mut HashSet<SourceRoot>) {
        // The database adds the standard library by itself.
        if root.kind(db) == SourceRootKind::Stdlib || !seen.insert(root) {
            return;
        }
        for edge in root.dependencies(db) {
            self.add(db, edge.root, seen);
        }
        let mut spec = SourceRootSpec::new(db.root_directory(root), root.kind(db))
            .depending_on(root.dependencies(db).clone())
            .claiming(root.claim(db));
        spec.self_name = root.self_name(db);
        spec.interface.clone_from(root.interface(db));
        let files = (db.root_files(root).into_iter())
            .map(|file| (db.file_location(file).to_path_buf(), file.text(db).clone()))
            .collect();
        self.packages.push(PackageCopy { root, spec, files });
    }

    /// Runs the macros and checks the result.
    pub(crate) fn check(
        self,
        expand: &MacroExpander,
        is_cancelled: &AtomicBool,
    ) -> Result<DiagnosticCandidate, LspError> {
        let stopped = || LspError::Internal("the macros were stopped".to_string());
        if is_cancelled.load(Ordering::Relaxed) {
            return Err(stopped());
        }
        let failed = |error: String| LspError::Internal(format!("cannot copy a project: {error}"));
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let mut copies: HashMap<SourceRoot, SourceRoot> = HashMap::new();
        for PackageCopy {
            root,
            mut spec,
            files,
        } in self.packages
        {
            // The standard library has no copy here, and neither does a package that
            // this one is a dependency of.
            spec.dependencies = (spec.dependencies.into_iter())
                .filter_map(|Dependency { name, root }| {
                    let root = *copies.get(&root)?;
                    Some(Dependency { name, root })
                })
                .collect();
            let copy = db
                .add_source_root(spec)
                .map_err(|error| failed(error.to_string()))?;
            let files = (files.iter()).map(|(path, text)| (path.as_path(), text.as_str()));
            db.set_root_files(copy, files)
                .map_err(|error| failed(error.to_string()))?;
            copies.insert(root, copy);
        }
        expand(&mut db, is_cancelled);
        if is_cancelled.load(Ordering::Relaxed) {
            return Err(stopped());
        }
        let mut candidate = diagnostics::collect_candidate(&db, self.revision, copies[&self.root]);
        candidate.root = self.root;
        Ok(candidate)
    }
}
