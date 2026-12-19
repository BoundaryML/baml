//! Which package a path belongs to, where that package's files are, how the
//! packages of a workspace are laid out, and which packages they use.
//!
//! A package is a folder with a `baml.toml` and a `baml_src/`, which holds its
//! `.baml` files. A workspace is a folder with a `baml.workspace.toml`; its
//! packages are the folders directly inside its `apps/` and `packages/` that
//! have a `baml.toml`, and no `.baml` file in it may be outside a package.
//! Outside a workspace a package can do without the `baml.toml`.
//!
//! [`Packages`] reads each package and follows each dependency once. Every host
//! asks it through [`ProjectFiles`], so the CLI, the language server and the
//! browser agree; the CLI refuses what has a [`Problem`], an editor shows it.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub use baml_packages::{BAML_LOCK, BAML_WORKSPACE_LOCK, store::Store};
use baml_packages::{PackageId, Wanted, lock::Lockfile};
pub use baml_parser::names::package_name_like;
use baml_parser::names::{Position, why_refused};
use baml_project_root::{
    BAML_TOML, BAML_WORKSPACE_TOML, find_baml_project_root_from_ancestors, project_source_root,
};

mod files;
mod problem;

#[cfg(not(target_arch = "wasm32"))]
pub use files::NativeFiles;
pub use files::{FileMap, ProjectFiles, Walked, is_project_file, without_dots};
pub use problem::{Fault, Problem, ProblemKind, Problems};

use crate::manifest::{self, BamlToml, DependencySpec, WorkspaceToml};

/// The folder of a workspace for things that are run or shipped. Nothing can
/// depend on them.
pub const APPS_DIR: &str = "apps";
/// The folder of a workspace for code that its packages share.
pub const PACKAGES_DIR: &str = "packages";

/// Where a path is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Location {
    /// The top of the workspace it is in.
    pub workspace: Option<PathBuf>,
    /// The folder of the package it is in.
    pub package: Option<PathBuf>,
}

/// Find the package and the workspace that `path` is in. The nearest of each
/// counts, and a package around a workspace is not a part of it. Only outside a
/// workspace can a `baml_src/` without a `baml.toml` make a package.
pub fn locate(files: &dyn ProjectFiles, path: &Path) -> Location {
    let workspace = path
        .ancestors()
        .find(|dir| files.is_file(&dir.join(BAML_WORKSPACE_TOML)))
        .map(Path::to_path_buf);
    let package = find_baml_project_root_from_ancestors(
        path.ancestors()
            .take_while(|dir| workspace.as_ref().is_none_or(|top| dir.starts_with(top))),
        |dir| files.is_file(&dir.join(BAML_TOML)),
        |dir| workspace.is_none() && files.is_dir(&project_source_root(dir)),
    )
    .map(Path::to_path_buf);
    Location { workspace, package }
}

/// What a folder of a workspace is for, by where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The workspace itself.
    Top,
    /// Directly in `apps/`: a package that nothing can depend on.
    App,
    /// Directly in `packages/`: a package that others can use.
    Shared,
    /// No package can be here.
    Elsewhere,
}

impl Place {
    /// The place of `folder` in the workspace at `top`.
    pub fn of(top: &Path, folder: &Path) -> Self {
        let mut parts = match folder.strip_prefix(top) {
            Ok(path) => path.iter(),
            Err(_) => return Self::Elsewhere,
        };
        match (parts.next(), parts.next(), parts.next()) {
            (None, ..) => Self::Top,
            (Some(dir), Some(_), None) if dir == APPS_DIR => Self::App,
            (Some(dir), Some(_), None) if dir == PACKAGES_DIR => Self::Shared,
            _ => Self::Elsewhere,
        }
    }

    pub fn holds_packages(self) -> bool {
        matches!(self, Self::App | Self::Shared)
    }
}

/// A package as it is written, whatever is wrong with it, and as one project
/// uses it.
///
/// The folder alone does not say which package this is. A package of the
/// registry is unpacked once and used by every project, and a folder can be a
/// dependency of two projects; each project's lockfile says which versions its
/// dependencies are. So a package is its folder together with that lockfile.
#[derive(Debug)]
pub struct Package {
    /// The folder with its `baml.toml` and its `baml_src/`.
    pub root: PathBuf,
    /// The lockfile that says which versions it and everything it uses get
    /// ([`lock_path`] of the package it was read for). Its dependencies are
    /// packages under the same one.
    pub lock: PathBuf,
    /// The text of its `baml.toml`; `None` if it has none.
    pub text: Option<String>,
    /// Empty if it can't be read.
    pub manifest: BamlToml,
    /// `[package].name`. The name of its folder if it has no `baml.toml`, or
    /// one like it if the one written can't be used.
    pub name: String,
    /// What has to change in the package itself.
    pub problems: Vec<Problem>,
    /// The entries of its `[dependencies]`, in the order written.
    pub dependencies: Vec<Dependency>,
}

/// An entry in `[dependencies]`.
#[derive(Debug)]
pub struct Dependency {
    pub key: String,
    /// The folder it is written to be in, whether anything is there or not.
    pub written: Option<PathBuf>,
    /// The package of the registry it is, if it is taken from there.
    pub wanted: Option<Wanted>,
    /// The folder of the package it leads to.
    pub root: Result<PathBuf, Problem>,
}

/// Read the package at `root`, without following its dependencies.
pub fn read_package(files: &dyn ProjectFiles, root: &Path) -> Package {
    read_package_under(files, root, lock_path(files, root))
}

/// Read the package at `root` as a project whose lockfile is `lock` uses it,
/// without following its dependencies.
fn read_package_under(files: &dyn ProjectFiles, root: &Path, lock: PathBuf) -> Package {
    let path = root.join(BAML_TOML);
    let mut package = Package {
        root: root.to_path_buf(),
        lock,
        text: None,
        manifest: BamlToml::default(),
        name: folder_name(root),
        problems: Vec::new(),
        dependencies: Vec::new(),
    };
    let no_sources = (!files.is_dir(&project_source_root(root))).then(|| {
        let root = root.to_path_buf();
        Problem::new(&path, ProblemKind::NoSourceFolder { root })
    });
    if !files.is_file(&path) {
        package.problems.extend(no_sources);
        return package;
    }
    package.name = name_for_folder(root);
    let unusable = |why: String| Problem::new(&path, ProblemKind::Manifest { why });
    match read_manifest(files, &path, &mut package.text, manifest::parse) {
        Ok(manifest) => package.manifest = manifest,
        Err(problem) => {
            package.problems.push(problem);
            return package;
        }
    }
    if let Err(error) = manifest::reject_stdlib_only_tables(&package.manifest, &path) {
        package.problems.push(unusable(error.to_string()));
        return package;
    }
    match checked_name(&package.manifest) {
        Ok(name) => package.name = name,
        Err(reason) => package.problems.push(Problem::new(
            &path,
            ProblemKind::Name {
                reason,
                suggestion: suggested_name(root, &package.manifest),
                has_table: package.manifest.package.is_some(),
            },
        )),
    }
    package.problems.extend(no_sources);
    package
}

/// Read the manifest at `path`, leaving its text in `text`.
fn read_manifest<T>(
    files: &dyn ProjectFiles,
    path: &Path,
    text: &mut Option<String>,
    parse: impl FnOnce(&str) -> Result<T, toml::de::Error>,
) -> Result<T, Problem> {
    let failed = |what: &str, error: &dyn std::fmt::Display| {
        let why = format!("failed to {what} {}: {error}", path.display());
        Problem::new(path, ProblemKind::Manifest { why })
    };
    let read = files
        .read_to_string(path)
        .map_err(|error| failed("read", &error))?;
    parse(text.insert(read)).map_err(|error| failed("parse", &error))
}

/// `[package].name`, or why it can't be used.
fn checked_name(manifest: &BamlToml) -> Result<String, String> {
    let package = manifest
        .package
        .as_ref()
        .ok_or("It has no `[package]` table.")?;
    let name = package.name.as_deref().ok_or("It has no `name`.")?;
    if name.trim().is_empty() {
        return Err("`name` cannot be empty.".to_string());
    }
    match why_not_a_package_name(name) {
        Some(reason) => Err(format!("`{name}` can't be a package name: {reason}.")),
        None => Ok(name.to_string()),
    }
}

/// A name the package could have, from the one it has or from its folder.
fn suggested_name(root: &Path, manifest: &BamlToml) -> String {
    let written = manifest
        .package
        .as_ref()
        .and_then(|package| package.name.as_deref())
        .filter(|name| !name.trim().is_empty());
    match written {
        Some(name) => package_name_like(name),
        None => name_for_folder(root),
    }
}

/// Why `name` can't be the name of a package; `None` if it can.
pub fn why_not_a_package_name(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        return Some("it is empty".to_string());
    }
    why_refused(name, Position::Package)
}

/// The package name for the folder at `root`.
pub fn name_for_folder(root: &Path) -> String {
    package_name_like(&folder_name(root))
}

fn folder_name(root: &Path) -> String {
    let name = root.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// The packages read so far, with every package they use.
pub struct Packages<'a> {
    files: &'a dyn ProjectFiles,
    /// The folders to leave out when looking for files in no package.
    skip: &'static [&'static str],
    /// Each by its folder and then its lockfile: the same folder is one
    /// package for each lockfile it was read under.
    read: BTreeMap<(PathBuf, PathBuf), Package>,
    /// The lockfile of each package that was asked for itself ([`Self::load`]).
    own: BTreeMap<PathBuf, PathBuf>,
    /// What the `baml.workspace.toml` of each workspace says.
    shared: BTreeMap<PathBuf, Result<WorkspaceToml, Problem>>,
    /// What each lockfile read so far says, by its path. One that is not there
    /// is empty.
    locks: BTreeMap<PathBuf, Result<Lockfile, String>>,
    /// Where the packages of a registry are unpacked, if anywhere.
    store: Option<Store>,
}

/// Where a `[dependencies]` entry says its package is.
enum Written {
    Path(String),
    Workspace,
    Registry(Wanted),
    /// A folder for this repository and a package of the registry for whoever
    /// uses the published package.
    Both(String, Wanted),
}

impl Written {
    fn of(spec: &DependencySpec) -> Result<Self, Fault> {
        let wanted = match (&spec.package, &spec.version) {
            (None, None) => None,
            (Some(package), Some(version)) => {
                Some(Wanted::parse(package, version).map_err(Fault::Wanted)?)
            }
            (Some(_), None) | (None, Some(_)) => return Err(Fault::NoSource),
        };
        match (&spec.path, spec.workspace, wanted) {
            (Some(path), None, None) => Ok(Self::Path(path.clone())),
            (Some(path), None, Some(wanted)) => Ok(Self::Both(path.clone(), wanted)),
            (None, None, Some(wanted)) => Ok(Self::Registry(wanted)),
            (None, Some(true), None) => Ok(Self::Workspace),
            _ => Err(Fault::NoSource),
        }
    }
}

/// What a `[dependencies]` entry leads to, before it is looked for.
enum Source {
    /// A path, and the folder it starts from.
    Folder(PathBuf, String),
    Registry(Wanted),
}

/// The lockfile that says which versions the package at `root` and everything
/// it uses get: its workspace's, or its own if it is in none.
pub fn lock_path(files: &dyn ProjectFiles, root: &Path) -> PathBuf {
    match locate(files, root).workspace {
        Some(top) => top.join(BAML_WORKSPACE_LOCK),
        None => root.join(BAML_LOCK),
    }
}

impl<'a> Packages<'a> {
    pub fn new(files: &'a dyn ProjectFiles) -> Self {
        Self {
            files,
            skip: &["node_modules"],
            read: BTreeMap::new(),
            own: BTreeMap::new(),
            shared: BTreeMap::new(),
            locks: BTreeMap::new(),
            store: files.package_store(),
        }
    }

    /// With `store` as the place the packages of a registry are unpacked,
    /// whatever the host's is.
    #[must_use]
    pub fn with_store(self, store: Store) -> Self {
        Self {
            store: Some(store),
            ..self
        }
    }

    /// Where the packages of a registry are unpacked, if anywhere.
    pub fn store(&self) -> Option<&Store> {
        self.store.as_ref()
    }

    /// For any folder an editor may open: without those that are large and
    /// never hold projects, even when no `.gitignore` names them.
    pub fn for_editor(files: &'a dyn ProjectFiles) -> Self {
        Self {
            skip: &["node_modules", "target", "dist"],
            ..Self::new(files)
        }
    }

    /// The package at `root` as [`Self::load`] read it for itself, if it did.
    pub fn get(&self, root: &Path) -> Option<&Package> {
        self.under(root, self.own.get(root)?)
    }

    /// The package at `root` that `by` uses, if it has been read: the one
    /// under the lockfile of `by`.
    pub fn used_by(&self, by: &Package, root: &Path) -> Option<&Package> {
        self.under(root, &by.lock)
    }

    fn under(&self, root: &Path, lock: &Path) -> Option<&Package> {
        self.read.get(&(root.to_path_buf(), lock.to_path_buf()))
    }

    /// In path order, and for one folder in the order of its lockfiles. A
    /// folder is here once for each lockfile it was read under.
    pub fn iter(&self) -> impl Iterator<Item = &Package> {
        self.read.values()
    }

    /// The files below `dir` that the layout of a project depends on.
    pub fn project_files_below(&self, dir: &Path) -> Walked {
        self.files.project_files_below(dir, self.skip)
    }

    /// Read the package at `root` and every package it uses, directly or not.
    ///
    /// A package of the registry is the version that the lockfile of `root`
    /// gives it ([`lock_path`]), for everything read on the way. What was read
    /// under another lockfile is another package, and is not used.
    pub fn load(&mut self, root: &Path) -> &Package {
        let lock = match self.own.get(root) {
            Some(lock) => lock.clone(),
            None => {
                let lock = lock_path(self.files, root);
                self.own.insert(root.to_path_buf(), lock.clone());
                lock
            }
        };
        let mut pending = vec![root.to_path_buf()];
        while let Some(root) = pending.pop() {
            let key = (root, lock.clone());
            if self.read.contains_key(&key) {
                continue;
            }
            let (root, _) = &key;
            let mut package = read_package_under(self.files, root, lock.clone());
            for (name, spec) in &package.manifest.dependencies {
                let dependency = self.resolve(root, name, spec, &lock);
                pending.extend(dependency.root.clone());
                package.dependencies.push(dependency);
            }
            self.read.insert(key, package);
        }
        self.get(root).expect("it was just read")
    }

    /// Which version's source the package at `root` is, if it is one this host
    /// unpacked from the registry.
    pub fn published(&self, root: &Path) -> Option<PackageId> {
        let (id, _) = self.store.as_ref()?.holds(root)?;
        Some(id)
    }

    /// Where the entry `key` of the package at `package` leads. `lock` is the
    /// lockfile that says which versions are used.
    fn resolve(
        &mut self,
        package: &Path,
        key: &str,
        spec: &DependencySpec,
        lock: &Path,
    ) -> Dependency {
        let manifest = package.join(BAML_TOML);
        let published = self.published(package);
        let here = |path: String| Ok(Source::Folder(package.to_path_buf(), path));
        let source = match Written::of(spec) {
            Ok(Written::Path(path)) => here(path),
            Ok(Written::Registry(wanted)) => Ok(Source::Registry(wanted)),
            // A published package's folder for a dependency is its author's,
            // and is not among its files.
            Ok(Written::Both(_, wanted)) if published.is_some() => Ok(Source::Registry(wanted)),
            Ok(Written::Both(path, _)) => here(path),
            Ok(Written::Workspace) => match locate(self.files, package).workspace {
                Some(top) => self.shared_source(&top, key, &manifest),
                None => Err(Problem::dependency(&manifest, key, Fault::InNoWorkspace)),
            },
            Err(fault) => Err(Problem::dependency(&manifest, key, fault)),
        };
        self.follow(&manifest, key, source, published.as_ref(), lock)
    }

    /// Where the entry `key` in the `[dependencies]` of the workspace at `top`
    /// leads.
    fn resolve_shared(&mut self, top: &Path, key: &str) -> Dependency {
        let manifest = top.join(BAML_WORKSPACE_TOML);
        let source = self.shared_source(top, key, &manifest);
        self.follow(&manifest, key, source, None, &top.join(BAML_WORKSPACE_LOCK))
    }

    /// What `key = { workspace = true }` in the manifest `used_in` stands for:
    /// the entry `key` of the workspace at `top`, whose paths start there.
    fn shared_source(&mut self, top: &Path, key: &str, used_in: &Path) -> Result<Source, Problem> {
        let fault = match self.workspace_manifest(top)?.dependencies.get(key) {
            Some(spec) => match Written::of(spec) {
                Ok(Written::Path(path) | Written::Both(path, _)) => {
                    return Ok(Source::Folder(top.to_path_buf(), path));
                }
                Ok(Written::Registry(wanted)) => return Ok(Source::Registry(wanted)),
                Ok(Written::Workspace) => Fault::SharedWithoutPath,
                Err(fault) => fault,
            },
            None => Fault::NotShared {
                used_in: used_in.to_path_buf(),
            },
        };
        let manifest = top.join(BAML_WORKSPACE_TOML);
        Err(Problem::dependency(&manifest, key, fault))
    }

    fn workspace_manifest(&mut self, top: &Path) -> Result<&WorkspaceToml, Problem> {
        let read = self.shared.entry(top.to_path_buf()).or_insert_with(|| {
            let path = top.join(BAML_WORKSPACE_TOML);
            read_manifest(self.files, &path, &mut None, manifest::parse_workspace)
        });
        read.as_ref().map_err(Clone::clone)
    }

    /// What the lockfile at `path` says. One that is not there says nothing.
    pub fn lockfile(&mut self, path: &Path) -> Result<&Lockfile, String> {
        let files = self.files;
        let read = self.locks.entry(path.to_path_buf()).or_insert_with(|| {
            if !files.is_file(path) {
                return Ok(Lockfile::default());
            }
            let text = files
                .read_to_string(path)
                .map_err(|error| error.to_string())?;
            Lockfile::parse(&text).map_err(|error| error.to_string())
        });
        read.as_ref().map_err(Clone::clone)
    }

    /// The folder of `wanted`, which a published package `of` asks for, or one
    /// of the project's own if there is none.
    fn locked_folder(
        &mut self,
        wanted: &Wanted,
        of: Option<&PackageId>,
        lock: &Path,
    ) -> Result<PathBuf, Fault> {
        let Some(store) = self.store.clone() else {
            return Err(Fault::NoStore(Box::new(wanted.clone())));
        };
        let files = self.files;
        let locked = self.lockfile(lock).map_err(|why| Fault::Lock {
            lock: lock.to_path_buf(),
            why,
        })?;
        let id = match of {
            Some(of) => locked.for_dependency_of(of, wanted),
            None => locked.for_project(wanted),
        };
        let Some(id) = id else {
            return Err(Fault::NotLocked {
                wanted: Box::new(wanted.clone()),
                lock: lock.to_path_buf(),
            });
        };
        let archive = &locked
            .get(id)
            .expect("it is one of the lockfile's")
            .source
            .sha256;
        let folder = store.folder(id, archive);
        if files.is_dir(&folder) {
            Ok(folder)
        } else {
            let id = Box::new(id.clone());
            Err(Fault::NotDownloaded { id, folder })
        }
    }

    /// `key` in `manifest`, which leads to `source`. `published` is the
    /// version the manifest is of, if it is a published package's.
    fn follow(
        &mut self,
        manifest: &Path,
        key: &str,
        source: Result<Source, Problem>,
        published: Option<&PackageId>,
        lock: &Path,
    ) -> Dependency {
        let (written, wanted) = match &source {
            Ok(Source::Folder(base, path)) => (Some(without_dots(&base.join(path))), None),
            Ok(Source::Registry(wanted)) => (None, Some(wanted.clone())),
            Err(_) => (None, None),
        };
        let root = if why_refused(key, Position::Dependency).is_some() {
            Err(Problem::dependency(manifest, key, Fault::Reserved))
        } else {
            source.and_then(|source| {
                let found = match source {
                    Source::Folder(base, path) => self.usable_folder(&base, &path, key),
                    Source::Registry(wanted) => self.locked_folder(&wanted, published, lock),
                };
                found.map_err(|fault| Problem::dependency(manifest, key, fault))
            })
        };
        Dependency {
            key: key.to_string(),
            written,
            wanted,
            root,
        }
    }

    /// The folder that `written` leads to from `base`, if a package can depend
    /// on it.
    fn usable_folder(&self, base: &Path, written: &str, key: &str) -> Result<PathBuf, Fault> {
        let files = self.files;
        let resolved = base.join(written);
        let Some(found) = files.real_path(&resolved) else {
            let instead = locate(files, base).workspace.and_then(|top| {
                let folder = top.join(PACKAGES_DIR).join(key);
                let is_package = files.is_file(&folder.join(BAML_TOML));
                is_package.then(|| path_to_shared(&top, base, &folder))?
            });
            return Err(Fault::NotFound {
                written: written.to_string(),
                resolved,
                instead,
            });
        };
        if !files.is_dir(&found) {
            return Err(Fault::NotAFolder(found));
        }
        let Some(top) = locate(files, &found).workspace else {
            return Ok(found);
        };
        let has_manifest = files.is_file(&found.join(BAML_TOML));
        match Place::of(&top, &found) {
            Place::App | Place::Shared if !has_manifest => {
                let missing = missing_manifest(files, &found, Vec::new());
                Err(Fault::NoManifest(Box::new(missing)))
            }
            Place::App => Err(Fault::App(found)),
            Place::Shared => Ok(found),
            Place::Top | Place::Elsewhere if !has_manifest => {
                Err(Fault::NotAPackage { top, folder: found })
            }
            Place::Top | Place::Elsewhere => {
                // In its own workspace, the check of the layout says so.
                if locate(files, base).workspace.as_ref() == Some(&top) {
                    return Ok(found);
                }
                let problem = misplaced_package(files, &top, &found);
                Err(Fault::Misplaced(Box::new(problem)))
            }
        }
    }

    /// Read every package of the workspace at `top`, and check its layout.
    pub fn load_workspace(&mut self, top: &Path) -> Workspace {
        let files = self.files;
        let (folders, unreadable) = folders_for_packages(files, top);
        let found = self.project_files_below(top);
        let mut problems: Vec<Problem> = self.workspace_manifest(top).err().into_iter().collect();
        // The walk could not read `apps/` and `packages/` either.
        let more = found
            .unreadable
            .into_iter()
            .filter(|(path, _)| !unreadable.iter().any(|known| known.path == *path))
            .map(|(path, why)| Problem::new(path, ProblemKind::Unreadable { why }));
        problems.extend(more);
        problems.extend(unreadable);

        let mut layout = check_layout(files, top, &folders, &found.files);
        problems.append(&mut layout.problems);
        let mut members = Vec::new();
        for root in layout.packages {
            match linked_package(files, top, &root) {
                Some(problem) => problems.push(problem),
                None => {
                    problems.extend(self.load(&root).problems.iter().cloned());
                    members.push(root);
                }
            }
        }
        problems.extend(self.shared_names(top, &members));
        let dependency_problems = self.dependency_problems(top, &members, &problems);
        Workspace {
            members,
            problems,
            dependency_problems,
            warnings: layout.warnings,
        }
    }

    /// The keys of the workspace file that aren't known.
    pub fn unknown_workspace_fields(&mut self, top: &Path) -> Vec<String> {
        self.workspace_manifest(top)
            .map(manifest::unknown_workspace_field_warnings)
            .unwrap_or_default()
    }

    /// One problem for each name that more than one of `members` has.
    fn shared_names(&self, top: &Path, members: &[PathBuf]) -> Vec<Problem> {
        let mut by_name: BTreeMap<&str, Vec<PathBuf>> = BTreeMap::new();
        for package in members.iter().filter_map(|root| self.get(root)) {
            if package.problems.is_empty() {
                let sharing = by_name.entry(&package.name).or_default();
                sharing.push(package.root.clone());
            }
        }
        by_name
            .into_iter()
            .filter(|(_, roots)| roots.len() > 1)
            .map(|(name, roots)| {
                let (top, name) = (top.to_path_buf(), name.to_string());
                let path = roots[1].join(BAML_TOML);
                Problem::new(path, ProblemKind::SharedName { top, name, roots })
            })
            .collect()
    }

    /// The entries in `[dependencies]` of the workspace at `top` and of its
    /// `members` that can't be used, without what `known` already says.
    fn dependency_problems(
        &mut self,
        top: &Path,
        members: &[PathBuf],
        known: &[Problem],
    ) -> Vec<Problem> {
        let mut found: Vec<Problem> = Vec::new();
        let mut add = |problem: &Problem| {
            let is_known = known
                .iter()
                .chain(&found)
                .any(|known| known == problem || problem.is_explained_by(known));
            if !is_known {
                found.push(problem.clone());
            }
        };
        let keys: Vec<String> = match self.workspace_manifest(top) {
            Ok(manifest) => manifest.dependencies.keys().cloned().collect(),
            Err(_) => Vec::new(),
        };
        let mut unusable: BTreeSet<String> = BTreeSet::new();
        for key in keys {
            if let Err(problem) = &self.resolve_shared(top, &key).root {
                add(problem);
                unusable.insert(key);
            }
        }
        for package in members.iter().filter_map(|root| self.get(root)) {
            for dependency in &package.dependencies {
                // Said about the workspace's own entry.
                let is_shared =
                    package.manifest.dependencies[&dependency.key].workspace == Some(true);
                if is_shared && unusable.contains(&dependency.key) {
                    continue;
                }
                if let Err(problem) = &dependency.root {
                    add(problem);
                }
            }
        }
        found
    }

    /// What to do so that `file` can use `name`, if that is another package of
    /// its workspace that its own package doesn't depend on.
    pub fn undeclared(&mut self, file: &Path, name: &str) -> Option<String> {
        let files = self.files;
        let location = locate(files, file);
        let (top, package) = (location.workspace?, location.package?);
        if self.load(&package).manifest.dependencies.contains_key(name) {
            return None;
        }
        let found = package_folders(files, &top).into_iter().find(|folder| {
            let manifest = &self.load(folder).manifest;
            let declared = manifest
                .package
                .as_ref()
                .and_then(|package| package.name.as_deref());
            *folder != package && declared == Some(name)
        })?;
        if Place::of(&top, &found) == Place::App {
            return Some(format!(
                "`{name}` is an app of this workspace, and nothing can depend on an app. Move the \
                 code they share into a package in `{PACKAGES_DIR}/` and depend on that"
            ));
        }
        let real = files.real_path(&found);
        let leads_here = |dependency: &Dependency| {
            real.is_some() && dependency.root.as_ref().ok() == real.as_ref()
        };
        let own = &self.get(&package).expect("it was read above").dependencies;
        if let Some(Dependency { key, .. }) = own.iter().find(|entry| leads_here(entry)) {
            return Some(format!(
                "This package depends on `{name}` under the name `{key}`, so write `{key}.` instead"
            ));
        }
        let source = if leads_here(&self.resolve_shared(&top, name)) {
            "workspace = true".to_string()
        } else {
            format!("path = \"{}\"", path_to_shared(&top, &package, &found)?)
        };
        Some(format!(
            "`{name}` is a package of this workspace that this package doesn't depend on. Add \
             `{name} = {{ {source} }}` under `[dependencies]` in `{}`",
            package.join(BAML_TOML).display()
        ))
    }
}

/// A workspace whose packages have been read.
#[derive(Debug)]
pub struct Workspace {
    /// The folders of its packages.
    pub members: Vec<PathBuf>,
    /// What has to change in its layout and its manifests before all of it can
    /// be loaded, with the problems of its `members`.
    pub problems: Vec<Problem>,
    /// The `[dependencies]` that can't be used.
    pub dependency_problems: Vec<Problem>,
    /// What looks like a mistake, but stops nothing.
    pub warnings: Vec<Problem>,
}

/// The folders of the packages of the workspace at `top`.
pub fn package_folders(files: &dyn ProjectFiles, top: &Path) -> Vec<PathBuf> {
    let (mut folders, _) = folders_for_packages(files, top);
    folders.retain(|folder| files.is_file(&folder.join(BAML_TOML)));
    folders
}

/// The folders directly in `apps/` and `packages/`, where the packages of the
/// workspace at `top` are.
fn folders_for_packages(files: &dyn ProjectFiles, top: &Path) -> (Vec<PathBuf>, Vec<Problem>) {
    let mut folders = Vec::new();
    let mut problems = Vec::new();
    for dir in [APPS_DIR, PACKAGES_DIR].map(|folder| top.join(folder)) {
        match files.folders_in(&dir) {
            Ok(found) => folders.extend(found),
            Err(error) => {
                let why = format!("{}: {error}", dir.display());
                problems.push(Problem::new(dir, ProblemKind::Unreadable { why }));
            }
        }
    }
    (folders, problems)
}

/// Where the files of a workspace are.
struct Layout {
    /// The folders for packages that have a `baml.toml`.
    packages: Vec<PathBuf>,
    problems: Vec<Problem>,
    warnings: Vec<Problem>,
}

/// Check that each of `found`, the project files of the workspace at `top`, is
/// where one can be. `folders` are those for packages.
fn check_layout(
    files: &dyn ProjectFiles,
    top: &Path,
    folders: &[PathBuf],
    found: &[PathBuf],
) -> Layout {
    let mut packages = folders.to_vec();
    packages.retain(|folder| files.is_file(&folder.join(BAML_TOML)));
    let mut problems = Vec::new();
    let is_in = |path: &Path, folders: &[&Path]| folders.iter().any(|dir| path.starts_with(dir));

    // A workspace inside this one is one mistake, whatever is in it.
    let mut misplaced: Vec<&Path> = Vec::new();
    for (path, inner) in named(found, BAML_WORKSPACE_TOML) {
        if inner != top && !is_in(inner, &misplaced) {
            let (top, inner_root) = (top.to_path_buf(), inner.to_path_buf());
            let kind = ProblemKind::NestedWorkspace {
                top,
                inner: inner_root,
            };
            problems.push(Problem::new(path, kind));
            misplaced.push(inner);
        }
    }
    let nested = misplaced.clone();
    for (_, folder) in named(found, BAML_TOML) {
        if !packages.iter().any(|package| package == folder) && !is_in(folder, &nested) {
            problems.push(misplaced_package(files, top, folder));
            misplaced.push(folder);
        }
    }

    // Each BAML file is in a package, in a folder for one, or in neither.
    let mut outside: BTreeMap<&PathBuf, Vec<PathBuf>> = BTreeMap::new();
    let mut unclaimed: BTreeMap<&PathBuf, Vec<PathBuf>> = BTreeMap::new();
    let mut stray: Vec<PathBuf> = Vec::new();
    for path in found {
        if path.extension() != Some(OsStr::new("baml")) || is_in(path, &misplaced) {
            continue;
        }
        match folders.iter().find(|folder| path.starts_with(folder)) {
            Some(folder) if !packages.contains(folder) => {
                unclaimed.entry(folder).or_default().push(path.clone());
            }
            Some(folder) if !path.starts_with(project_source_root(folder)) => {
                outside.entry(folder).or_default().push(path.clone());
            }
            Some(_) => {}
            None => stray.push(path.clone()),
        }
    }
    // One message for each folder that only lacks its `baml.toml`, with the
    // file to create.
    for (folder, inside) in unclaimed {
        problems.push(missing_manifest(files, folder, inside));
    }
    if let Some(first) = stray.first() {
        let (path, top) = (first.clone(), top.to_path_buf());
        problems.push(Problem::new(
            path,
            ProblemKind::InNoPackage { top, files: stray },
        ));
    }
    let warnings = outside
        .into_iter()
        // Without the folder, loading the package says to make it.
        .filter(|(root, _)| files.is_dir(&project_source_root(root)))
        .map(|(root, files)| {
            let kind = ProblemKind::OutsideSources {
                top: top.to_path_buf(),
                root: root.clone(),
                files,
            };
            Problem::new(root.join(BAML_TOML), kind)
        })
        .collect();
    Layout {
        packages,
        problems,
        warnings,
    }
}

/// The files called `name`, each with its folder.
fn named<'a>(files: &'a [PathBuf], name: &'a str) -> impl Iterator<Item = (&'a Path, &'a Path)> {
    files
        .iter()
        .filter(move |path| path.file_name() == Some(OsStr::new(name)))
        .filter_map(|path| Some((path.as_path(), path.parent()?)))
}

/// The problem with a package of the workspace at `top` whose folder is a link.
/// Dependencies lead to the folder behind it, so it would be two packages.
fn linked_package(files: &dyn ProjectFiles, top: &Path, root: &Path) -> Option<Problem> {
    let target = files.real_path(root)?;
    let expected = files.real_path(top)?.join(root.strip_prefix(top).ok()?);
    (target != expected).then(|| {
        let (path, top, root) = (root.join(BAML_TOML), top.to_path_buf(), root.to_path_buf());
        Problem::new(path, ProblemKind::Linked { top, root, target })
    })
}

/// The problem with a `baml.toml` in `folder`, which is not where the packages
/// of the workspace at `top` are.
pub fn misplaced_package(files: &dyn ProjectFiles, top: &Path, folder: &Path) -> Problem {
    let outer = folder
        .ancestors()
        .skip(1)
        .take_while(|dir| *dir != top)
        .find(|dir| files.is_file(&dir.join(BAML_TOML)))
        .map(Path::to_path_buf);
    let (top, root) = (top.to_path_buf(), folder.to_path_buf());
    Problem::new(
        folder.join(BAML_TOML),
        ProblemKind::Misplaced { top, root, outer },
    )
}

/// The problem with a folder of a workspace that has BAML files, `inside`, but
/// no `baml.toml`.
fn missing_manifest(files: &dyn ProjectFiles, root: &Path, inside: Vec<PathBuf>) -> Problem {
    Problem::new(
        root.join(BAML_TOML),
        ProblemKind::NoManifest {
            root: root.to_path_buf(),
            files: inside,
            has_source_folder: files.is_dir(&project_source_root(root)),
        },
    )
}

/// What to say about the `.baml` files of the package at `root` that an ignore
/// file leaves out, if there are any.
pub fn ignored_sources(files: &dyn ProjectFiles, root: &Path) -> Option<Problem> {
    let ignored = files.ignored_package_files(&project_source_root(root));
    (!ignored.is_empty()).then(|| {
        let kind = ProblemKind::Ignored {
            top: locate(files, root).workspace,
            root: root.to_path_buf(),
            files: ignored,
        };
        Problem::new(root.join(BAML_TOML), kind)
    })
}

/// What to write in the manifest in `from` to lead to `package`, a folder in the
/// `packages/` of the workspace at `top`.
fn path_to_shared(top: &Path, from: &Path, package: &Path) -> Option<String> {
    let folder = package.file_name()?.to_str()?;
    Some(match Place::of(top, from) {
        Place::Top => format!("{PACKAGES_DIR}/{folder}"),
        Place::Shared => format!("../{folder}"),
        Place::App | Place::Elsewhere => format!("../../{PACKAGES_DIR}/{folder}"),
    })
}

#[cfg(test)]
mod tests {
    use std::{fs, path::MAIN_SEPARATOR};

    use baml_project_root::BAML_SRC_DIR;

    use super::*;

    struct Project(tempfile::TempDir);

    impl Project {
        /// A project with `files`, and with a `baml_src/` next to each
        /// `baml.toml`.
        fn new(files: &[(&str, &str)]) -> Self {
            let project = Self(tempfile::tempdir().unwrap());
            for (path, text) in files {
                project.write(path, text);
                if let Some(package) = path.strip_suffix(BAML_TOML) {
                    let sources = project.root().join(package).join(BAML_SRC_DIR);
                    fs::create_dir_all(sources).unwrap();
                }
            }
            project
        }

        fn root(&self) -> PathBuf {
            fs::canonicalize(self.0.path()).unwrap()
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// `text` without the folder the project is in, and with `/` between
        /// folders on every platform.
        fn relative(&self, text: &str) -> String {
            let root = self.root().display().to_string();
            let text = text.replace(&format!("{root}{MAIN_SEPARATOR}"), "");
            let text = text.replace(&root, "TOP");
            if cfg!(windows) {
                text.replace('\\', "/")
            } else {
                text
            }
        }

        fn package_error(&self, root: &str) -> String {
            let package = read_package(&NativeFiles, &self.root().join(root));
            self.relative(&Problems(package.problems).to_string())
        }

        fn problems(&self) -> Vec<String> {
            let workspace = Packages::new(&NativeFiles).load_workspace(&self.root());
            workspace
                .problems
                .iter()
                .chain(&workspace.dependency_problems)
                .map(|problem| self.relative(&problem.to_string()))
                .collect()
        }

        /// The one problem with the workspace.
        fn problem(&self) -> String {
            let mut problems = self.problems();
            assert_eq!(problems.len(), 1, "{problems:#?}");
            problems.remove(0)
        }
    }

    /// Where the entry `key` of the package at `root` leads.
    fn leads_to(root: &Path, key: &str) -> Result<PathBuf, Problem> {
        let mut packages = Packages::new(&NativeFiles);
        let mut entries = packages.load(root).dependencies.iter();
        entries.find(|entry| entry.key == key).unwrap().root.clone()
    }

    fn named(name: &str) -> String {
        format!("[package]\nname = \"{name}\"\n")
    }

    #[test]
    fn a_package_without_baml_src_is_told_to_make_one() {
        let project = Project::new(&[("a.baml", ""), ("shop/a.baml", "")]);
        let advice = "`shop` has no `baml_src/` folder, which a project's BAML files have to be \
                      in.\nCreate `shop/baml_src/` and move the `.baml` files into it.";
        assert_eq!(project.package_error("shop"), advice);
        project.write("shop/baml.toml", &named("shop"));
        assert_eq!(project.package_error("shop"), advice);
        // A file is no folder.
        project.write("shop/baml_src", "");
        assert_eq!(project.package_error("shop"), advice);
    }

    #[test]
    fn an_unusable_name_and_a_missing_baml_src_are_reported_together() {
        let project = Project::new(&[]);
        project.write("baml.toml", "[package]\nname = \"my-app\"\n");
        let error = project.package_error("");
        assert!(
            error.starts_with(
                "`baml.toml` has to change: `my-app` can't be a package name: a package name has \
                 only lowercase letters, digits and `_`, and doesn't start with a digit.\n\
                 Set this in its `[package]` table:\n\n    \
                 name = \"my_app\"\n\n"
            ),
            "{error}"
        );
        assert!(error.contains("has no `baml_src/` folder"), "{error}");
        project.write("baml.toml", &named("my_app"));
        project.write("baml_src/main.baml", "");
        let package = read_package(&NativeFiles, &project.root());
        assert_eq!(package.problems, []);
        assert_eq!(package.name, "my_app");
    }

    #[test]
    fn outside_a_workspace_a_package_needs_no_manifest() {
        let project = Project::new(&[("My-Shop/baml_src/a.baml", "")]);
        let root = project.root().join("My-Shop");
        let package = read_package(&NativeFiles, &root);
        assert_eq!((package.name.as_str(), package.text), ("My-Shop", None));
        assert_eq!(
            locate(&NativeFiles, &root.join("baml_src")).package,
            Some(root.clone())
        );
        project.write("baml.workspace.toml", "");
        assert_eq!(locate(&NativeFiles, &root).package, None);
    }

    #[test]
    fn a_manifest_without_a_name_gets_one_to_write() {
        for (text, reason) in [
            ("", "no `[package]` table"),
            ("[package]\n", "no `name`"),
            ("[package]\nname = \" \"\n", "cannot be empty"),
        ] {
            let project = Project::new(&[("my-shop/baml.toml", text)]);
            let error = project.package_error("my-shop");
            assert!(error.contains(reason), "{error}");
            assert!(error.ends_with("    name = \"my_shop\""), "{error}");
            assert_eq!(
                error.contains("\n    [package]\n"),
                text.is_empty(),
                "{error}"
            );
        }
    }

    #[test]
    fn a_missing_manifest_is_given_in_full() {
        let project = Project::new(&[("my-shop/baml_src/a.baml", ""), ("flat/a.baml", "")]);
        let missing = |root: &str| {
            let problem = missing_manifest(&NativeFiles, &project.root().join(root), Vec::new());
            project.relative(&problem.to_string())
        };
        assert_eq!(
            missing("my-shop"),
            "`my-shop` has no `baml.toml`, which every package of a workspace needs. Create \
             `my-shop/baml.toml` with:\n\n    [package]\n    name = \"my_shop\""
        );
        assert!(
            missing("flat").ends_with(
                "    name = \"flat\"\n\nand move its `.baml` files into `flat/baml_src/`."
            )
        );
    }

    #[test]
    fn paths_belong_to_the_nearest_package_and_workspace() {
        let project = Project::new(&[
            ("baml.toml", ""),
            ("ws/baml.workspace.toml", ""),
            ("ws/apps/web/baml.toml", ""),
            ("ws/apps/web/pages/a.baml", ""),
            ("ws/docs/a.md", ""),
            ("plain/a.baml", ""),
        ]);
        let root = project.root();
        let at = |path: &str| locate(&NativeFiles, &root.join(path));
        assert_eq!(
            at("ws/apps/web/pages/a.baml"),
            Location {
                workspace: Some(root.join("ws")),
                package: Some(root.join("ws/apps/web")),
            }
        );
        for path in ["ws", "ws/apps", "ws/docs"] {
            assert_eq!(
                at(path),
                Location {
                    workspace: Some(root.join("ws")),
                    package: None,
                },
                "{path}"
            );
        }
        assert_eq!(
            at("plain"),
            Location {
                workspace: None,
                package: Some(root),
            }
        );
    }

    #[test]
    fn packages_are_directly_in_apps_and_packages() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("apps/web/baml.toml", &named("web")),
            ("apps/site/package.json", ""),
            ("packages/auth/baml.toml", &named("auth")),
            ("packages/auth/oauth/_x/a.baml", ""),
            ("packages/tool/Cargo.toml", ""),
            (".gitignore", "node_modules/\n"),
            (".ignore", "node_modules/\n"),
            ("node_modules/x/baml.toml", ""),
            ("node_modules/x/a.baml", ""),
        ]);
        let mut packages = Packages::new(&NativeFiles);
        let workspace = packages.load_workspace(&project.root());
        assert_eq!(workspace.problems, []);
        let names: Vec<_> = packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["web", "auth"]);
    }

    #[test]
    fn the_top_is_never_a_package() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("baml.toml", &named("shop")),
            ("main.baml", ""),
        ]);
        let problem = project.problem();
        assert!(
            problem.contains("the top of a workspace is never a package"),
            "{problem}"
        );
        assert!(
            problem.contains("`apps/`") && problem.contains("`packages/`"),
            "{problem}"
        );
    }

    #[test]
    fn a_package_anywhere_else_is_misplaced() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("tools/report/baml.toml", &named("report")),
            ("tools/report/a.baml", ""),
        ]);
        let problem = project.problem();
        assert!(
            problem.contains("`tools/report/` is a package in the wrong place"),
            "{problem}"
        );
        assert!(problem.contains("`packages/report/`"), "{problem}");

        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("packages/payments/baml.toml", &named("payments")),
            ("packages/payments/stripe/baml.toml", &named("stripe")),
        ]);
        let problem = project.problem();
        assert!(
            problem.contains("inside the package `packages/payments/`"),
            "{problem}"
        );

        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("inner/baml.workspace.toml", ""),
            ("inner/packages/auth/baml.toml", &named("auth")),
            ("inner/packages/auth/baml_src/a.baml", ""),
        ]);
        let problem = project.problem();
        assert!(
            problem.starts_with("`inner/` is a second workspace inside `TOP`"),
            "{problem}"
        );
        assert_eq!(
            Packages::new(&NativeFiles)
                .load_workspace(&project.root().join("inner"))
                .problems,
            []
        );
    }

    /// A second workspace is an error on its own file, even with nothing in it.
    #[test]
    fn an_empty_second_workspace_is_an_error() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("packages/auth/baml.toml", &named("auth")),
            ("packages/auth/baml.workspace.toml", ""),
        ]);
        let workspace = Packages::new(&NativeFiles).load_workspace(&project.root());
        let [problem] = workspace.problems.as_slice() else {
            panic!("{:#?}", workspace.problems);
        };
        let path = project.root().join("packages/auth/baml.workspace.toml");
        assert_eq!(problem.path, path);
    }

    /// A workspace file that can't be read is the one problem: whether the
    /// dependencies it shares are fine is unknown.
    #[test]
    fn a_broken_workspace_file_is_reported_once() {
        let project = workspace_with_dependency("[dependencies", "auth = { workspace = true }");
        let problem = project.problem();
        assert!(problem.contains("baml.workspace.toml"), "{problem}");
    }

    #[cfg(unix)]
    #[test]
    fn a_package_is_not_a_link() {
        let project = workspace_with_dependency("", "auth = { path = \"../auth\" }");
        let elsewhere = Project::new(&[("baml.toml", &named("tools"))]);
        let link = project.root().join("packages/tools");
        std::os::unix::fs::symlink(elsewhere.root(), link).unwrap();
        let problem = project.problem();
        assert!(
            problem.starts_with("`packages/tools/` is a link to"),
            "{problem}"
        );
    }

    /// Files that can't be seen would otherwise be left out without a word.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_can_not_be_read_is_an_error() {
        use std::os::unix::fs::PermissionsExt;

        for folder in ["tools/secret", "packages"] {
            let project = Project::new(&[
                ("baml.workspace.toml", ""),
                ("apps/web/baml.toml", &named("web")),
                (&format!("{folder}/a.txt"), ""),
            ]);
            let set_mode = |mode| {
                let path = project.root().join(folder);
                fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            };
            set_mode(0o000);
            // Root reads everything.
            let is_readable = fs::read_dir(project.root().join(folder)).is_ok();
            let problems = project.problems();
            set_mode(0o755);
            if is_readable {
                continue;
            }
            assert_eq!(problems.len(), 1, "{problems:#?}");
            assert!(
                problems[0].starts_with("can't look for BAML files in")
                    && problems[0].contains(folder),
                "{problems:#?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn every_folder_that_can_not_be_read_is_named() {
        use std::os::unix::fs::PermissionsExt;

        let folders = ["apps", "apps-old/secret"];
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("apps/a.txt", ""),
            ("apps-old/secret/a.txt", ""),
        ]);
        let set_mode = |mode| {
            for folder in folders {
                let path = project.root().join(folder);
                fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            }
        };
        set_mode(0o000);
        // Root reads everything.
        let is_readable = fs::read_dir(project.root().join("apps")).is_ok();
        let problems = project.problems();
        set_mode(0o755);
        assert!(is_readable || problems.len() == 2, "{problems:#?}");
    }

    #[test]
    fn a_file_in_no_package_is_an_error() {
        let project = Project::new(&[("baml.workspace.toml", ""), ("main.baml", "")]);
        let problem = project.problem();
        assert!(
            problem.starts_with("`main.baml` is in no package of the workspace `TOP`"),
            "{problem}"
        );
        for index in 0..6 {
            project.write(&format!("_notes/{index}.baml"), "");
        }
        let problem = project.problem();
        assert!(
            problem.contains("7 `.baml` files are in no package"),
            "{problem}"
        );
        assert!(
            problem.contains("- _notes/0.baml") && problem.contains("and 2 more"),
            "{problem}"
        );
    }

    #[test]
    fn a_folder_of_packages_that_has_baml_files_needs_a_manifest() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("packages/auth/user.baml", ""),
            ("packages/auth/oauth/a.baml", ""),
        ]);
        let problem = project.problem();
        assert!(
            problem.starts_with("`packages/auth` has no `baml.toml`"),
            "{problem}"
        );
    }

    #[test]
    fn two_packages_can_not_share_a_name() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("apps/auth/baml.toml", &named("auth")),
            ("packages/auth/baml.toml", &named("auth")),
        ]);
        let problem = project.problem();
        assert!(
            problem.starts_with("`apps/auth/` and `packages/auth/` have the same name, `auth`"),
            "{problem}"
        );
    }

    fn workspace_with_dependency(shared: &str, dependency: &str) -> Project {
        Project::new(&[
            ("baml.workspace.toml", shared),
            (
                "packages/search/baml.toml",
                &format!("{}[dependencies]\n{dependency}\n", named("search")),
            ),
            ("packages/auth/baml.toml", &named("auth")),
            ("apps/web/baml.toml", &named("web")),
        ])
    }

    #[test]
    fn dependencies_are_paths_or_come_from_the_workspace() {
        let shared = "[dependencies]\nauth = { path = \"packages/auth\" }\n";
        for dependency in [
            "identity = { path = \"../auth\" }",
            "auth = { workspace = true }",
        ] {
            let project = workspace_with_dependency(shared, dependency);
            let workspace = Packages::new(&NativeFiles).load_workspace(&project.root());
            assert_eq!(workspace.problems, []);
            assert_eq!(workspace.dependency_problems, []);
            let key = dependency.split_once(' ').unwrap().0;
            assert_eq!(
                leads_to(&workspace.members[2], key),
                Ok(project.root().join("packages/auth"))
            );
        }
    }

    #[test]
    fn unusable_dependencies_say_what_to_write() {
        for (shared, dependency, expected) in [
            (
                "",
                "auth = { workspace = true }",
                "has no `auth` in its `[dependencies]`",
            ),
            (
                "[dependencies]\nauth = { workspace = true }",
                "auth = { workspace = true }",
                "is the workspace's own entry, so it cannot say `workspace = true`",
            ),
            (
                "",
                "auth = {}",
                "has to say where the package is, in one of these ways",
            ),
            (
                "",
                "auth = { workspace = false }",
                "has to say where the package is",
            ),
            (
                "",
                "auth = { package = \"acme/auth\" }",
                "has to say where the package is",
            ),
            (
                "",
                "auth = { package = \"acme/auth\", version = \"one\" }",
                "`one` is not a version requirement such as `^2.1`",
            ),
            (
                "",
                "auth = { path = \"../auth\", workspace = true }",
                "has to say where the package is",
            ),
            ("", "auth = { path = \"../nope\" }", "does not exist"),
            ("", "log = { path = \"../auth\" }", "is reserved"),
            (
                "",
                "web = { path = \"../../apps/web\" }",
                "nothing can depend on an app",
            ),
            (
                "[dependencies]\nweb = { path = \"apps/web\" }",
                "web = { workspace = true }",
                "nothing can depend on an app",
            ),
        ] {
            let problem = workspace_with_dependency(shared, dependency).problem();
            assert!(problem.contains(expected), "{dependency}: {problem}");
        }
        let alone = Project::new(&[("baml.toml", "[dependencies]\nauth = { workspace = true }")]);
        let problem = leads_to(&alone.root(), "auth").unwrap_err();
        assert!(
            problem.to_string().contains("is in no workspace"),
            "{problem}"
        );
    }

    #[test]
    fn a_dependency_outside_the_folders_for_packages_is_told_where_they_are() {
        let project = workspace_with_dependency("", "docs = { path = \"../../docs\" }");
        project.write("docs/notes.md", "");
        let problem = project.problem();
        assert!(problem.contains("leads to `docs/`"), "{problem}");
        assert!(problem.contains("directly inside `packages/`"), "{problem}");
        assert!(!problem.contains("[package]"), "{problem}");
    }

    #[test]
    fn a_misplaced_package_of_another_workspace_can_not_be_used() {
        let project = Project::new(&[
            ("other/baml.workspace.toml", ""),
            ("other/tools/lib/baml.toml", &named("lib")),
            (
                "app/baml.toml",
                "[dependencies]\nlib = { path = \"../other/tools/lib\" }",
            ),
        ]);
        let problem = leads_to(&project.root().join("app"), "lib").unwrap_err();
        assert!(
            problem.to_string().contains("in the wrong place"),
            "{problem}"
        );
    }

    #[test]
    fn a_path_that_leads_nowhere_is_corrected() {
        let project = workspace_with_dependency("", "auth = { path = \"packages/auth\" }");
        project.write("packages/auth/baml.toml", &named("auth"));
        project.write("packages/auth/baml_src/a.baml", "");
        let problem = project.problem();
        assert!(problem.contains("Did you mean `path = \"../"), "{problem}");
    }

    #[test]
    fn unusable_shared_dependencies_are_reported_before_a_package_uses_them() {
        for (entry, expected) in [
            ("gone = { path = \"packages/gone\" }", "does not exist"),
            (
                "web = { path = \"apps/web\" }",
                "nothing can depend on an app",
            ),
            ("log = { path = \"packages/auth\" }", "is reserved"),
            ("docs = { path = \"docs\" }", "directly inside `packages/`"),
        ] {
            let project = Project::new(&[
                ("baml.workspace.toml", &format!("[dependencies]\n{entry}\n")),
                ("apps/web/baml.toml", &named("web")),
                ("apps/web/baml_src/a.baml", ""),
                ("packages/auth/baml.toml", &named("auth")),
                ("packages/auth/baml_src/a.baml", ""),
                ("docs/notes.md", ""),
            ]);
            let problem = project.problem();
            assert!(problem.contains(expected), "{entry}: {problem}");
            assert!(problem.contains("baml.workspace.toml"), "{problem}");
        }
    }

    #[test]
    fn files_that_are_not_read_are_named() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("packages/auth/baml.toml", &named("auth")),
            ("packages/auth/baml_src/a.baml", ""),
            ("packages/auth/baml_src/env/b.baml", ""),
            ("packages/auth/.ignore", "env/\n"),
            ("packages/auth/extra.baml", ""),
        ]);
        let workspace = Packages::new(&NativeFiles).load_workspace(&project.root());
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        let [warning] = workspace.warnings.as_slice() else {
            panic!("{:?}", workspace.warnings);
        };
        assert_eq!(
            warning.to_string(),
            "baml doesn't read `packages/auth/extra.baml`, because a package's BAML files are in \
             its `baml_src/`. Move it into `packages/auth/baml_src/`."
        );
        let auth = project.root().join("packages/auth");
        let ignored = ignored_sources(&NativeFiles, &auth).unwrap().to_string();
        assert!(ignored.contains("`env/b.baml`"), "{ignored}");
        for index in 0..7 {
            project.write(&format!("packages/auth/baml_src/env/{index}.baml"), "");
        }
        let ignored = ignored_sources(&NativeFiles, &auth).unwrap().to_string();
        assert!(ignored.contains("8 `.baml` files ("), "{ignored}");
        assert!(ignored.contains(", 3 more)"), "{ignored}");
    }

    #[test]
    fn baml_files_outside_the_packages_can_be_moved_deleted_or_ignored() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("node_modules/lib/baml.toml", ""),
            ("node_modules/lib/baml_src/a.baml", ""),
            ("docs/x.baml", ""),
        ]);
        let problem = project.problem();
        assert!(problem.contains("`docs/x.baml`"), "{problem}");
        assert!(problem.contains("`.gitignore` or `.ignore`"), "{problem}");
        project.write(".ignore", "docs/\n");
        assert!(project.problems().is_empty());
        // In a folder that could be a package.
        project.write("packages/ui-kit/src/a.baml", "");
        let problem = project.problem();
        assert!(problem.contains("name = \"ui_kit\""), "{problem}");
        assert!(
            problem.ends_with("move `src/a.baml` into one, or delete it."),
            "{problem}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_dependency_is_one_problem() {
        use std::os::unix::fs::PermissionsExt;
        let project = workspace_with_dependency("", "lib = { path = \"../lib\" }");
        project.write("packages/lib/baml.toml", &named("lib"));
        project.write("packages/lib/baml_src/a.baml", "");
        let lib = project.root().join("packages/lib");
        let set = |mode| {
            std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set(0o000);
        // The superuser can read everything.
        let readable = std::fs::read_dir(&lib).is_ok();
        let problems = project.problems();
        set(0o755);
        if !readable {
            assert_eq!(problems.len(), 1, "{problems:#?}");
            assert!(!problems[0].contains("has no `baml.toml`"), "{problems:#?}");
        }
    }

    #[test]
    fn only_a_dependency_in_a_workspace_needs_a_manifest() {
        let project = Project::new(&[
            (
                "packages/app/baml.toml",
                "[dependencies]\nid = { path = \"../auth\" }",
            ),
            ("packages/auth/baml_src/a.baml", ""),
        ]);
        let found = || leads_to(&project.root().join("packages/app"), "id");
        assert_eq!(found(), Ok(project.root().join("packages/auth")));
        project.write("baml.workspace.toml", "");
        let message = project.relative(&found().unwrap_err().to_string());
        assert!(
            message
                .starts_with("dependency `id` can't be loaded: `packages/auth` has no `baml.toml`"),
            "{message}"
        );
    }

    /// A store in a folder of its own, with the sources of `(id, digest byte,
    /// manifest)` unpacked in it.
    fn store_with(sources: &[(&str, &str, &str)]) -> (tempfile::TempDir, Store) {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(&fs::canonicalize(home.path()).unwrap());
        for (id, byte, manifest) in sources {
            let folder = store.folder(&id.parse().unwrap(), &byte.repeat(32).parse().unwrap());
            fs::create_dir_all(folder.join(BAML_SRC_DIR)).unwrap();
            fs::write(folder.join(BAML_TOML), manifest).unwrap();
        }
        (home, store)
    }

    fn lock_entry(id: &str, byte: &str, dependencies: &[&str]) -> String {
        let (package, version) = id.split_once(' ').unwrap();
        let dependencies: Vec<String> = dependencies.iter().map(|id| format!("\"{id}\"")).collect();
        format!(
            "\n[[package]]\npackage = \"{package}\"\nversion = \"{version}\"\nuuid = \
             \"0193a6a2-7d4f-7b62-a3f5-0c8a0e3b5a11\"\nsha256 = \"{}\"\nsize = 1\ndependencies = \
             [{}]\n",
            byte.repeat(32),
            dependencies.join(", ")
        )
    }

    #[test]
    fn one_unpacked_package_is_a_package_for_each_lockfile_that_uses_it() {
        let published = |name: &str, dependencies: &str| {
            format!(
                "[package]\norganization = \"acme\"\nname = \"{name}\"\nversion = \
                 \"1.0.0\"\npublish = true\n[dependencies]\n{dependencies}"
            )
        };
        let (_home, store) = store_with(&[
            (
                "acme/http 2.1.0",
                "aa",
                &published(
                    "http",
                    "json = { package = \"acme/json\", version = \"^1\" }\n",
                ),
            ),
            ("acme/json 1.4.0", "bb", &published("json", "")),
            ("acme/json 1.5.0", "cc", &published("json", "")),
        ]);
        let folder = |id: &str, byte: &str| {
            store.folder(&id.parse().unwrap(), &byte.repeat(32).parse().unwrap())
        };
        let manifest = "[package]\nname = \"app\"\n[dependencies]\nhttp = { package = \
                        \"acme/http\", version = \"^2\" }\n";
        let project = |json: &str, byte: &str| {
            let project = Project::new(&[("baml.toml", manifest)]);
            let lock = format!(
                "version = 1\n{}{}",
                lock_entry("acme/http 2.1.0", "aa", &[json]),
                lock_entry(json, byte, &[])
            );
            project.write(BAML_LOCK, &lock);
            project
        };
        let (older, newer) = (
            project("acme/json 1.4.0", "bb"),
            project("acme/json 1.5.0", "cc"),
        );
        // Both are read into the same packages, as an editor with both open does.
        let mut packages = Packages::new(&NativeFiles).with_store(store.clone());
        packages.load(&older.root());
        packages.load(&newer.root());
        let http = folder("acme/http 2.1.0", "aa");
        let json_of = |project: &Project| {
            let app = packages.get(&project.root()).unwrap();
            assert_eq!(app.dependencies[0].root, Ok(http.clone()));
            let http = packages.used_by(app, &http).unwrap();
            http.dependencies[0].root.clone().unwrap()
        };
        assert_eq!(json_of(&older), folder("acme/json 1.4.0", "bb"));
        assert_eq!(json_of(&newer), folder("acme/json 1.5.0", "cc"));
        // The one folder is two packages.
        assert_eq!(
            packages
                .iter()
                .filter(|package| package.root == http)
                .count(),
            2
        );
    }

    #[test]
    fn a_package_of_the_registry_is_the_version_the_lockfile_gives_it() {
        let published = |name: &str, dependencies: &str| {
            format!(
                "[package]\norganization = \"acme\"\nname = \"{name}\"\nversion = \
                 \"1.0.0\"\npublish = true\n[dependencies]\n{dependencies}"
            )
        };
        let (_home, store) = store_with(&[
            (
                "acme/http 2.1.0",
                "aa",
                // The folder is its author's. Whoever uses the package gets the version.
                &published(
                    "http",
                    "json = { path = \"../json\", package = \"acme/json\", version = \"^1\" }\n",
                ),
            ),
            ("acme/json 1.4.0", "bb", &published("json", "")),
            ("acme/json 2.0.0", "cc", &published("json", "")),
        ]);
        let project = Project::new(&[
            (
                "baml.toml",
                "[package]\nname = \"app\"\n[dependencies]\nhttp = { package = \"acme/http\", \
                 version = \"^2\" }\njson = { package = \"acme/json\", version = \">=1\" }\nlocal \
                 = { path = \"local\", package = \"acme/local\", version = \"^1\" }\n",
            ),
            ("local/baml.toml", &named("local")),
        ]);
        let root = project.root();
        let load = |key: &str| {
            let mut packages = Packages::new(&NativeFiles).with_store(store.clone());
            packages.load(&root);
            let app = packages.get(&root).unwrap();
            let entry = app
                .dependencies
                .iter()
                .find(|entry| entry.key == key)
                .unwrap();
            let found = entry
                .root
                .clone()
                .map_err(|problem| project.relative(&problem.to_string()));
            let uses: Vec<PathBuf> = match &found {
                Ok(folder) => (packages.used_by(app, folder).unwrap().dependencies.iter())
                    .map(|entry| entry.root.clone().unwrap())
                    .collect(),
                Err(_) => Vec::new(),
            };
            (found, uses)
        };
        let folder = |id: &str, byte: &str| {
            store.folder(&id.parse().unwrap(), &byte.repeat(32).parse().unwrap())
        };

        // A folder that is also published is the folder, with no lockfile.
        assert_eq!(load("local").0, Ok(root.join("local")));
        assert_eq!(
            load("http").0.unwrap_err(),
            "dependency `http` in `baml.toml` is `acme/http ^2`, and `baml.lock` has no version \
             chosen for it. Run `baml check` without `--locked` to choose one."
        );
        let lock = format!(
            "version = 1\n{}{}{}",
            lock_entry("acme/http 2.1.0", "aa", &["acme/json 1.4.0"]),
            lock_entry("acme/json 1.4.0", "bb", &[]),
            lock_entry("acme/json 2.0.0", "cc", &[])
        );
        project.write(BAML_LOCK, &lock);
        // The project's own dependency gets the newest locked version it accepts, and a locked
        // package what it was given.
        assert_eq!(load("json").0, Ok(folder("acme/json 2.0.0", "cc")));
        assert_eq!(
            load("http"),
            (
                Ok(folder("acme/http 2.1.0", "aa")),
                vec![folder("acme/json 1.4.0", "bb")]
            )
        );
        // A version whose archive is another one is not the one that is unpacked.
        project.write(BAML_LOCK, &lock.replace(&"cc".repeat(32), &"dd".repeat(32)));
        let missing = load("json").0.unwrap_err();
        assert!(
            missing.starts_with(
                "dependency `json` in `baml.toml` is `acme/json 2.0.0`, which is not downloaded"
            ) && missing.ends_with("Run `baml check` to download it."),
            "{missing}"
        );
        project.write(BAML_LOCK, "version = 9\n");
        assert_eq!(
            load("json").0.unwrap_err(),
            "dependency `json` in `baml.toml` is a package of the registry, and `baml.lock` \
             cannot be read: it is in format 9, and this BAML reads format 1; a newer BAML wrote \
             it, so update BAML."
        );
    }

    #[test]
    fn a_workspace_shares_a_package_of_the_registry_and_has_one_lockfile() {
        let (_home, store) =
            store_with(&[("acme/json 1.4.0", "bb", "[package]\nname = \"json\"\n")]);
        let project = Project::new(&[
            (
                BAML_WORKSPACE_TOML,
                "[dependencies]\njson = { package = \"acme/json\", version = \"^1\" }\nbad = { \
                 package = \"json\", version = \"^1\" }\nhalf = { package = \"acme/json\" }\n",
            ),
            (
                "apps/shop/baml.toml",
                "[package]\nname = \"shop\"\n[dependencies]\njson = { workspace = true }\n",
            ),
        ]);
        project.write(
            BAML_WORKSPACE_LOCK,
            &format!("version = 1\n{}", lock_entry("acme/json 1.4.0", "bb", &[])),
        );
        let top = project.root();
        let mut packages = Packages::new(&NativeFiles).with_store(store.clone());
        let workspace = packages.load_workspace(&top);
        let problems: Vec<String> = (workspace.problems.iter())
            .chain(&workspace.dependency_problems)
            .map(|problem| project.relative(&problem.to_string()))
            .collect();
        assert_eq!(
            problems,
            [
                "dependency `bad` in `baml.workspace.toml`: `json` is not a package: spell it \
                 `organization/name`.",
                "dependency `half` in `baml.workspace.toml` has to say where the package is, in \
                 one of these ways: `half = { path = \"../half\" }`, `half = { package = \
                 \"organization/half\", version = \"^1.0\" }`, both of those together, or `half = \
                 { workspace = true }`."
            ]
        );
        let shop = packages.get(&top.join("apps/shop")).unwrap();
        let json = store.folder(
            &"acme/json 1.4.0".parse().unwrap(),
            &"bb".repeat(32).parse().unwrap(),
        );
        assert_eq!(shop.dependencies[0].root, Ok(json.clone()));
        assert_eq!(
            shop.dependencies[0].wanted.as_ref().unwrap().to_string(),
            "acme/json ^1"
        );
        assert_eq!(
            packages.published(&json).unwrap().to_string(),
            "acme/json 1.4.0"
        );
        assert_eq!(packages.published(&top.join("apps/shop")), None);
    }
}
