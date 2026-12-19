use std::path::{Path, PathBuf};

use anyhow::Result;
use baml_db::{ProjectDatabase, SourceRoot, baml_compiler2_emit::OptLevel, project_search_dir};

use crate::project_load::{
    ResolvedProject, Scope, Selected, build_db_from_sources, resolve_leniently, resolve_package,
    resolve_search_start,
};

pub(crate) const CLI_OPT_LEVEL: OptLevel = OptLevel::Two;

pub(crate) struct ProjectSession {
    pub(crate) resolved: ResolvedProject,
    pub(crate) db: ProjectDatabase,
    pub(crate) package: SourceRoot,
}

impl ProjectSession {
    pub(crate) fn open(from: Option<&Path>, name: Option<&str>, command: &str) -> Result<Self> {
        Self::open_package(&Scope::open(from)?.one(name, command)?)
    }

    pub(crate) fn open_package(package: &Selected) -> Result<Self> {
        Self::from_resolved(resolve_package(package)?)
    }

    pub(crate) fn open_lenient(
        from: Option<&Path>,
        name: Option<&str>,
        command: &str,
    ) -> Result<Self> {
        let resolved = match resolve_leniently(from, name, command)? {
            Some(resolved) => resolved,
            None => return Self::projectless(from),
        };
        Self::from_resolved(resolved)
    }

    pub(crate) fn projectless(from: Option<&Path>) -> Result<Self> {
        let folder = project_search_dir(&resolve_search_start(from)?);
        Self::from_resolved(ResolvedProject::projectless(folder))
    }

    fn from_resolved(resolved: ResolvedProject) -> Result<Self> {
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
        self.resolved.package.files.is_empty()
            && self
                .resolved
                .dependencies
                .iter()
                .all(|dep| dep.files.is_empty())
    }

    pub(crate) fn root(&self) -> &PathBuf {
        &self.resolved.package.root
    }

    pub(crate) fn needs_format_hint(&self) -> bool {
        self.resolved
            .package
            .files
            .iter()
            .any(|(_, source)| crate::run_command::source_needs_format_hint(source))
    }
}
