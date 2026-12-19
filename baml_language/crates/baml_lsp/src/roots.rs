use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use baml_base::{Name, SourceRoot, SourceRootKind};

pub const BUILTIN_PREFIX: &str = "<builtin>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootEntry {
    pub root: SourceRoot,
    pub path: PathBuf,
    pub self_name: Option<Name>,
    pub kind: SourceRootKind,
}

#[derive(Debug, Default)]
pub struct RootsView {
    entries: Vec<RootEntry>,
    by_path: Vec<(PathBuf, usize)>,
    stdlib_dir: Option<PathBuf>,
}

impl RootsView {
    pub fn new(entries: Vec<RootEntry>, stdlib_dir: Option<PathBuf>) -> Arc<Self> {
        let mut by_path: Vec<(PathBuf, usize)> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.path.clone(), index))
            .collect();
        by_path.sort();
        Arc::new(Self {
            entries,
            by_path,
            stdlib_dir,
        })
    }

    pub fn entries(&self) -> &[RootEntry] {
        &self.entries
    }

    pub fn iter_kind(&self, kind: SourceRootKind) -> impl Iterator<Item = &RootEntry> + '_ {
        self.entries.iter().filter(move |entry| entry.kind == kind)
    }

    pub fn workspace_roots(&self) -> impl Iterator<Item = &RootEntry> + '_ {
        self.iter_kind(SourceRootKind::Workspace)
    }

    pub fn root_for_path(&self, path: &Path) -> Option<&RootEntry> {
        let end = self
            .by_path
            .partition_point(|(root_path, _)| root_path.as_path() <= path);
        self.by_path[..end]
            .iter()
            .rev()
            .find(|(root_path, _)| path.starts_with(root_path))
            .map(|(_, index)| &self.entries[*index])
    }

    pub fn is_root_directory(&self, path: &Path) -> bool {
        self.by_path
            .binary_search_by(|(root_path, _)| root_path.as_path().cmp(path))
            .is_ok()
    }

    pub fn to_db_path(&self, presentation_path: &Path) -> PathBuf {
        match self
            .stdlib_dir
            .as_ref()
            .and_then(|dir| presentation_path.strip_prefix(dir).ok())
        {
            Some(rest) => {
                let mut db_path = String::from(BUILTIN_PREFIX);
                for component in rest.components() {
                    db_path.push('/');
                    db_path.push_str(&component.as_os_str().to_string_lossy());
                }
                PathBuf::from(db_path)
            }
            None => presentation_path.to_path_buf(),
        }
    }
}
