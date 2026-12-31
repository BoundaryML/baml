//! One shared setup path for every command that loads a BAML project.
//!
//! `check`, `run`, `test`, `pack`, `generate`, `describe`, and `codequality`
//! all need the same preamble — resolve the project, read sources, build the
//! salsa database — and [`ProjectSession`] is the single implementation.
//!
//! The phases stay separate on purpose:
//!
//! 1. [`ProjectSession::open`] / [`ProjectSession::open_lenient`] — resolve +
//!    read sources + build the salsa database. No expensive compiler work.
//! 2. [`ProjectSession::prime`] — parallel per-file semantic-index prime for
//!    commands that query whole-package aggregates without running the check
//!    collectors (which prime internally): `generate`, `describe`.

use std::path::{Path, PathBuf};

use anyhow::Result;
use baml_db::{OptLevel, ProjectDatabase, SourceRoot, project_search_dir};

use crate::project_load::{
    Loading, ResolvedProject, Scope, Selected, SourceCache, build_db_from_sources,
    not_in_a_project, resolve_package, resolve_search_start,
};

/// The optimization level every CLI compile uses (the emit default).
pub(crate) const CLI_OPT_LEVEL: OptLevel = OptLevel::Two;

/// A loaded project: the shared preamble every project-consuming command
/// starts from.
pub(crate) struct ProjectSession {
    pub(crate) resolved: ResolvedProject,
    pub(crate) db: ProjectDatabase,
    /// The user's package — the `Workspace` root the project's sources were
    /// added under — which every command-level query is asked of.
    pub(crate) package: SourceRoot,
}

impl ProjectSession {
    /// Strict open of the one package `command` acts on: the one called `name`,
    /// else the one `from` is in, else the only one. The session may still have
    /// zero files — commands own their empty-project error text.
    pub(crate) fn open(from: Option<&Path>, name: Option<&str>, command: &str) -> Result<Self> {
        Self::open_package(&Scope::open(from, Loading::Strict)?.one(name, command)?)
    }

    pub(crate) fn open_package(package: &Selected) -> Result<Self> {
        Self::from_resolved(resolve_package(
            package,
            Loading::Strict,
            &mut SourceCache::new(),
        )?)
    }

    /// Lenient open for introspection commands (`describe`): never fails on a
    /// missing or invalid `baml.toml`. Outside any project the session is an
    /// empty database rooted at the search directory — introspection always has
    /// *something* to work with.
    pub(crate) fn open_lenient(
        from: Option<&Path>,
        name: Option<&str>,
        command: &str,
    ) -> Result<Self> {
        match Self::read_lenient(from, name, command)? {
            Some(resolved) => Self::from_resolved(resolved),
            None if name.is_some() => Err(not_in_a_project(from)?),
            None => Self::projectless(from),
        }
    }

    /// The sources that [`Self::open_lenient`] would load, or `None` outside any
    /// project.
    pub(crate) fn read_lenient(
        from: Option<&Path>,
        name: Option<&str>,
        command: &str,
    ) -> Result<Option<ResolvedProject>> {
        let Some(scope) = Scope::find(from, Loading::Lenient)? else {
            return Ok(None);
        };
        let package = scope.one(name, command)?;
        resolve_package(&package, Loading::Lenient, &mut SourceCache::new()).map(Some)
    }

    /// A session with the standard library and no package's code.
    pub(crate) fn projectless(from: Option<&Path>) -> Result<Self> {
        let folder = project_search_dir(&resolve_search_start(from)?);
        Self::from_resolved(ResolvedProject::projectless(folder))
    }

    pub(crate) fn from_resolved(resolved: ResolvedProject) -> Result<Self> {
        let (db, package) = build_db_from_sources(&resolved)?;
        Ok(Self {
            resolved,
            db,
            package,
        })
    }

    /// Parallel per-file semantic-index prime. Commands that query
    /// whole-package aggregates *outside* the check collectors (`generate`,
    /// `describe`) call this so the aggregate fold is parallel-fed instead of
    /// a serial parse of the project. Harmless to call twice.
    pub(crate) fn prime(&self) {
        baml_db::prime_file_indexes_parallel(&self.db);
    }

    pub(crate) fn file_count(&self) -> usize {
        self.resolved.package.files.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.resolved.is_empty()
    }

    pub(crate) fn root(&self) -> &PathBuf {
        &self.resolved.package.root
    }
}
