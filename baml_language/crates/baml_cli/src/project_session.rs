use std::path::{Path, PathBuf};

use anyhow::Result;
use baml_db::{OptLevel, ProjectDatabase, SourceRoot, project_search_dir};

use crate::project_load::{
    Loading, ResolvedProject, Scope, Selected, SourceCache, build_db_from_sources,
    not_in_a_project, resolve_package, resolve_search_start,
};

pub(crate) const CLI_OPT_LEVEL: OptLevel = OptLevel::Two;

pub(crate) struct ProjectSession {
    pub(crate) resolved: ResolvedProject,
    pub(crate) db: ProjectDatabase,
    pub(crate) package: SourceRoot,
}

impl ProjectSession {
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
