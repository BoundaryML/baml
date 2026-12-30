//! The files that looking for packages reads, on a disk or in memory.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
};

use baml_project_root::{BAML_TOML, BAML_WORKSPACE_TOML};

/// What looking for packages needs from a filesystem.
pub trait ProjectFiles {
    fn is_file(&self, path: &Path) -> bool;
    fn is_dir(&self, path: &Path) -> bool;
    fn read_to_string(&self, path: &Path) -> io::Result<String>;
    /// `path` without links, `.` and `..`, or `None` if nothing is there.
    fn real_path(&self, path: &Path) -> Option<PathBuf>;
    /// The folders directly in `dir`, sorted; none if there is no `dir`.
    fn folders_in(&self, dir: &Path) -> io::Result<Vec<PathBuf>>;
    /// Every [project file](is_project_file) below `dir`, without those the
    /// host ignores and those in a folder called like one of `skip`.
    fn project_files_below(&self, dir: &Path, skip: &'static [&'static str]) -> Walked;
    /// The `.baml` files of the package whose source folder is `dir`, sorted.
    fn package_files(&self, dir: &Path) -> Vec<PathBuf>;
    /// The `.baml` files that an ignore file leaves out of
    /// [`Self::package_files`], sorted.
    fn ignored_package_files(&self, _dir: &Path) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Where the packages of a registry are unpacked on this host. None, the
    /// default, for a host that has no such place.
    fn package_store(&self) -> Option<baml_packages::store::Store> {
        None
    }
}

/// What a walk through folders found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Walked {
    /// Sorted.
    pub files: Vec<PathBuf>,
    /// The places it could not look in, with why.
    pub unreadable: Vec<(PathBuf, String)>,
}

/// Whether the layout of a project depends on the file at `path`.
pub fn is_project_file(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("baml"))
        || path
            .file_name()
            .is_some_and(|name| name == BAML_TOML || name == BAML_WORKSPACE_TOML)
}

/// The filesystem of the machine.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default, Clone, Copy)]
pub struct NativeFiles;

#[cfg(not(target_arch = "wasm32"))]
impl ProjectFiles for NativeFiles {
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }

    fn folders_in(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut folders = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            }
        }
        folders.sort();
        Ok(folders)
    }

    fn project_files_below(&self, dir: &Path, skip: &'static [&'static str]) -> Walked {
        crate::discovery::project_files_below(dir, skip)
    }

    fn package_files(&self, dir: &Path) -> Vec<PathBuf> {
        crate::discover_baml_files(dir)
    }

    fn ignored_package_files(&self, dir: &Path) -> Vec<PathBuf> {
        crate::discovery::ignored_baml_files(dir)
    }

    fn package_store(&self) -> Option<baml_packages::store::Store> {
        let home = baml_env::baml_home_from(baml_env::os_var("BAML_HOME"), std::env::home_dir());
        Some(baml_packages::store::Store::in_home(&home))
    }
}

/// `path` without `.` and `..`, for filesystems without links.
pub fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            _ => plain.push(component),
        }
    }
    plain
}

/// Files in memory, by absolute path. There are no links, and nothing is
/// ignored.
#[derive(Debug, Default, Clone)]
pub struct FileMap(pub BTreeMap<PathBuf, String>);

impl ProjectFiles for FileMap {
    fn is_file(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.0
            .keys()
            .any(|file| file != path && file.starts_with(path))
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        self.0
            .get(path)
            .cloned()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        let real = without_dots(path);
        (self.is_file(&real) || self.is_dir(&real)).then_some(real)
    }

    fn folders_in(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        let mut folders: Vec<PathBuf> = self
            .0
            .keys()
            .filter_map(|file| {
                let mut below = file.strip_prefix(dir).ok()?.components();
                let folder = below.next()?;
                below.next().map(|_| dir.join(folder))
            })
            .collect();
        folders.dedup();
        Ok(folders)
    }

    fn project_files_below(&self, dir: &Path, _skip: &'static [&'static str]) -> Walked {
        Walked {
            files: self
                .0
                .keys()
                .filter(|file| file.starts_with(dir) && is_project_file(file))
                .cloned()
                .collect(),
            unreadable: Vec::new(),
        }
    }

    fn package_files(&self, dir: &Path) -> Vec<PathBuf> {
        let in_inner_package = |file: &Path| {
            file.ancestors()
                .skip(1)
                .take_while(|folder| *folder != dir)
                .any(|folder| self.is_file(&folder.join(BAML_TOML)))
        };
        self.project_files_below(dir, &[])
            .files
            .into_iter()
            .filter(|file| file.extension() == Some(OsStr::new("baml")) && !in_inner_package(file))
            .collect()
    }
}
