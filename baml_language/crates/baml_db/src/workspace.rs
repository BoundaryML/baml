//! Which package a path belongs to, where that package's files are, and how
//! the packages of a workspace are laid out.
//!
//! A package is a folder with a `baml.toml` and a `baml_src/`, which holds its
//! `.baml` files. A workspace is a folder with a `baml.workspace.toml`; its
//! packages are the folders directly inside its `apps/` and `packages/` that
//! have a `baml.toml`, and no `.baml` file in it may be outside a package.
//! Outside a workspace a package can do without the `baml.toml`.
//!
//! Every host asks the same functions through [`ProjectFiles`], so the CLI, the
//! language server and the browser agree.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fmt, io,
    path::{Component, Path, PathBuf},
};

pub use baml_parser::names::package_name_like;
use baml_parser::names::{Position, why_refused};
use baml_project_root::{
    BAML_SRC_DIR, BAML_TOML, BAML_WORKSPACE_TOML, find_baml_project_root_from_ancestors,
    project_source_root,
};

use crate::manifest::{self, BamlToml, DependencySpec, WorkspaceToml};

/// The folder of a workspace for things that are run or shipped. Nothing can
/// depend on them.
pub const APPS_DIR: &str = "apps";
/// The folder of a workspace for code that its packages share.
pub const PACKAGES_DIR: &str = "packages";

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
    /// host ignores.
    fn project_files_below(&self, dir: &Path) -> Walked;
    /// The `.baml` files of the package whose source folder is `dir`, sorted.
    fn package_files(&self, dir: &Path) -> Vec<PathBuf>;
    /// The `.baml` files that an ignore file leaves out of
    /// [`Self::package_files`], sorted.
    fn ignored_package_files(&self, _dir: &Path) -> Vec<PathBuf> {
        Vec::new()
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

    fn project_files_below(&self, dir: &Path) -> Walked {
        crate::discovery::project_files_below(dir, |path| {
            path.file_name() == Some(OsStr::new("node_modules")) && path.is_dir()
        })
    }

    fn package_files(&self, dir: &Path) -> Vec<PathBuf> {
        crate::discover_baml_files(dir)
    }

    fn ignored_package_files(&self, dir: &Path) -> Vec<PathBuf> {
        crate::discovery::ignored_baml_files(dir)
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

    fn project_files_below(&self, dir: &Path) -> Walked {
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
        self.project_files_below(dir)
            .files
            .into_iter()
            .filter(|file| file.extension() == Some(OsStr::new("baml")) && !in_inner_package(file))
            .collect()
    }
}

/// Something about a project's files that has to change before it can be
/// loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file or folder to change.
    pub path: PathBuf,
    /// What is wrong and what to do about it.
    pub message: String,
}

impl Problem {
    fn new(path: impl Into<PathBuf>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Every problem found, reported together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problems(pub Vec<Problem>);

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("\n\n")?;
            }
            problem.fmt(f)?;
        }
        Ok(())
    }
}

impl std::error::Error for Problems {}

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

/// A package whose manifest has been read.
#[derive(Debug)]
pub struct Package {
    /// The folder with its `baml.toml` and its `baml_src/`.
    pub root: PathBuf,
    /// The text of its `baml.toml`; `None` if it has none.
    pub text: Option<String>,
    pub manifest: BamlToml,
    /// `[package].name`, or the name of its folder if it has no `baml.toml`.
    pub name: String,
}

/// Read the package at `root` and check its name and that it has a
/// `baml_src/`, reporting everything wrong with the two at once.
pub fn load_package(files: &dyn ProjectFiles, root: &Path) -> Result<Package, Problems> {
    let path = root.join(BAML_TOML);
    let no_sources = missing_source_folder(files, root);
    if !files.is_file(&path) {
        return match no_sources {
            Some(problem) => Err(Problems(vec![problem])),
            None => Ok(Package {
                root: root.to_path_buf(),
                text: None,
                manifest: BamlToml::default(),
                name: root
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            }),
        };
    }
    let (text, manifest) = read_manifest(files, &path, manifest::parse)?;
    if let Err(error) = manifest::reject_stdlib_only_tables(&manifest, &path) {
        return Err(Problems(vec![Problem::new(path, error.to_string())]));
    }
    let mut problems = Vec::new();
    let name = checked_name(&manifest).unwrap_or_else(|reason| {
        problems.push(unusable_name(root, &manifest, &reason));
        String::new()
    });
    problems.extend(no_sources);
    if !problems.is_empty() {
        return Err(Problems(problems));
    }
    Ok(Package {
        root: root.to_path_buf(),
        text: Some(text),
        manifest,
        name,
    })
}

/// The manifest of the package at `root`, also when [`load_package`] refuses
/// it. `None` if it can't be read.
pub fn manifest_as_written(files: &dyn ProjectFiles, root: &Path) -> Option<BamlToml> {
    read_manifest(files, &root.join(BAML_TOML), manifest::parse)
        .ok()
        .map(|(_, manifest)| manifest)
}

/// The problem with a package at `root` that has no `baml_src/`.
fn missing_source_folder(files: &dyn ProjectFiles, root: &Path) -> Option<Problem> {
    let source_root = project_source_root(root);
    (!files.is_dir(&source_root)).then(|| {
        Problem::new(
            root.join(BAML_TOML),
            format!(
                "`{}` has no `{BAML_SRC_DIR}/` folder, which a project's BAML files have to be \
                 in.\nCreate `{}/` and move the `.baml` files into it.",
                root.display(),
                source_root.display()
            ),
        )
    })
}

/// The problem with a manifest whose package has no usable name, with the line
/// to write.
fn unusable_name(root: &Path, manifest: &BamlToml, reason: &str) -> Problem {
    let path = root.join(BAML_TOML);
    let name = suggested_name(root, manifest);
    let fix = if manifest.package.is_some() {
        format!("Set this in its `[package]` table:\n\n    name = \"{name}\"")
    } else {
        format!("Add this to it:\n\n    [package]\n    name = \"{name}\"")
    };
    let message = format!("`{}` has to change: {reason}\n{fix}", path.display());
    Problem::new(path, message)
}

fn read_manifest<T>(
    files: &dyn ProjectFiles,
    path: &Path,
    parse: impl FnOnce(&str) -> Result<T, toml::de::Error>,
) -> Result<(String, T), Problems> {
    let failed = |what: &str, error: &dyn fmt::Display| {
        Problems(vec![Problem::new(
            path,
            format!("failed to {what} {}: {error}", path.display()),
        )])
    };
    let text = files
        .read_to_string(path)
        .map_err(|error| failed("read", &error))?;
    let manifest = parse(&text).map_err(|error| failed("parse", &error))?;
    Ok((text, manifest))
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
    package_name_like(&root.file_name().unwrap_or_default().to_string_lossy())
}

/// The problem with a folder of a workspace that has BAML files but no
/// `baml.toml`, with the whole file to create. `baml_files` are the files to
/// name.
pub fn missing_manifest(files: &dyn ProjectFiles, root: &Path, baml_files: &[&Path]) -> Problem {
    let path = root.join(BAML_TOML);
    let source_root = project_source_root(root);
    let move_files = if files.is_dir(&source_root) {
        String::new()
    } else {
        format!(
            "\n\nand move its `.baml` files into `{}/`.",
            source_root.display()
        )
    };
    let or_remove = if baml_files.is_empty() {
        String::new()
    } else {
        let them = if baml_files.len() == 1 { "it" } else { "them" };
        format!(
            "\n\nIf the folder isn't meant to be a BAML package, move {} into one, or delete \
             {them}.",
            counted(root, baml_files)
        )
    };
    let message = format!(
        "`{}` has no `{BAML_TOML}`, which every package of a workspace needs. Create `{}` \
         with:\n\n    [package]\n    name = \"{}\"{move_files}{or_remove}",
        root.display(),
        path.display(),
        name_for_folder(root),
    );
    Problem::new(path, message)
}

/// A workspace and its packages.
#[derive(Debug)]
pub struct Workspace {
    /// The folder with its `baml.workspace.toml`.
    pub root: PathBuf,
    pub manifest: WorkspaceToml,
    /// The packages that could be read, by folder.
    pub packages: Vec<Package>,
    /// What has to change in its layout and its manifests before all of it can
    /// be loaded.
    pub problems: Vec<Problem>,
    /// The `[dependencies]` that can't be used.
    pub dependency_problems: Vec<Problem>,
    /// What looks like a mistake, but stops nothing.
    pub warnings: Vec<Problem>,
}

/// The folders of the packages of the workspace at `root`.
pub fn package_folders(files: &dyn ProjectFiles, root: &Path) -> Vec<PathBuf> {
    folders_for_packages(files, root)
        .0
        .into_iter()
        .filter(|folder| files.is_file(&folder.join(BAML_TOML)))
        .collect()
}

/// The folders directly in `apps/` and `packages/`, where the packages of the
/// workspace at `root` are.
fn folders_for_packages(files: &dyn ProjectFiles, root: &Path) -> (Vec<PathBuf>, Vec<Problem>) {
    let mut folders = Vec::new();
    let mut problems = Vec::new();
    for dir in [APPS_DIR, PACKAGES_DIR].map(|folder| root.join(folder)) {
        match files.folders_in(&dir) {
            Ok(found) => folders.extend(found),
            Err(error) => problems.push(unreadable(&dir, &format!("{}: {error}", dir.display()))),
        }
    }
    (folders, problems)
}

fn unreadable(path: &Path, why: &str) -> Problem {
    Problem::new(
        path,
        format!(
            "can't look for BAML files in {why}\nMake it readable, or add it to a `.gitignore` or \
             an `.ignore` file if it has no BAML files."
        ),
    )
}

/// Read the workspace at `root` and check its layout.
pub fn load_workspace(files: &dyn ProjectFiles, root: &Path) -> Workspace {
    let mut problems = Vec::new();
    let manifest = read_manifest(
        files,
        &root.join(BAML_WORKSPACE_TOML),
        manifest::parse_workspace,
    );
    let manifest = match manifest {
        Ok((_, manifest)) => Some(manifest),
        Err(found) => {
            problems.extend(found.0);
            None
        }
    };

    let (folders, unreadable_folders) = folders_for_packages(files, root);
    let package_roots: Vec<&PathBuf> = folders
        .iter()
        .filter(|folder| files.is_file(&folder.join(BAML_TOML)))
        .collect();

    let found = files.project_files_below(root);
    // The walk could not read `apps/` and `packages/` either.
    problems.extend(
        found
            .unreadable
            .iter()
            .filter(|(path, _)| !unreadable_folders.iter().any(|known| known.path == *path))
            .map(|(path, why)| unreadable(path, why)),
    );
    problems.extend(unreadable_folders);

    // A workspace inside this one is one mistake, whatever is in it.
    let mut misplaced: Vec<&Path> = Vec::new();
    for (path, folder) in named(&found.files, BAML_WORKSPACE_TOML) {
        if folder != root && !misplaced.iter().any(|outer| folder.starts_with(outer)) {
            problems.push(nested_workspace(root, path, folder));
            misplaced.push(folder);
        }
    }
    let nested = misplaced.clone();
    for (_, folder) in named(&found.files, BAML_TOML) {
        if !package_roots.iter().any(|package| *package == folder)
            && !nested.iter().any(|outer| folder.starts_with(outer))
        {
            problems.push(misplaced_package(files, root, folder));
            misplaced.push(folder);
        }
    }
    let mut stray: Vec<&Path> = found
        .files
        .iter()
        .map(PathBuf::as_path)
        .filter(|path| path.extension() == Some(OsStr::new("baml")))
        .filter(|path| {
            !package_roots
                .iter()
                .any(|package| path.starts_with(package))
        })
        .filter(|path| !misplaced.iter().any(|folder| path.starts_with(folder)))
        .collect();
    // A folder that only lacks its `baml.toml` gets one message, with the file
    // to create.
    for folder in &folders {
        let (inside, rest): (Vec<&Path>, Vec<&Path>) =
            stray.into_iter().partition(|path| path.starts_with(folder));
        stray = rest;
        if !inside.is_empty() {
            problems.push(missing_manifest(files, folder, &inside));
        }
    }
    if !stray.is_empty() {
        problems.push(files_in_no_package(root, &stray));
    }

    let mut warnings = Vec::new();
    for package in &package_roots {
        let source_root = project_source_root(package);
        let outside: Vec<&Path> = found
            .files
            .iter()
            .map(PathBuf::as_path)
            .filter(|path| path.extension() == Some(OsStr::new("baml")))
            .filter(|path| path.starts_with(package) && !path.starts_with(&source_root))
            .filter(|path| !misplaced.iter().any(|folder| path.starts_with(folder)))
            .collect();
        // Without the folder, loading the package says to make it.
        if !outside.is_empty() && files.is_dir(&source_root) {
            warnings.push(Problem::new(
                package.join(BAML_TOML),
                format!(
                    "baml doesn't read {}, because a package's BAML files are in its \
                     `{BAML_SRC_DIR}/`. Move {} into `{}/`.",
                    counted(root, &outside),
                    if outside.len() == 1 { "it" } else { "them" },
                    from_top(root, &source_root)
                ),
            ));
        }
    }

    let mut packages = Vec::new();
    for package_root in package_roots {
        if let Some(problem) = linked_package(files, root, package_root) {
            problems.push(problem);
            continue;
        }
        match load_package(files, package_root) {
            Ok(package) => packages.push(package),
            Err(found) => problems.extend(found.0),
        }
    }
    problems.extend(shared_names(root, &packages));
    let mut dependency_problems: Vec<Problem> = Vec::new();
    let is_unreadable = |problem: &Problem| {
        problem
            .path
            .parent()
            .is_some_and(|folder| files.folders_in(folder).is_err())
    };
    let mut unusable: BTreeSet<&str> = BTreeSet::new();
    for (key, problem) in manifest
        .iter()
        .flat_map(|manifest| unusable_shared_dependencies(files, root, manifest))
    {
        unusable.insert(key);
        if !is_unreadable(&problem) {
            dependency_problems.push(problem);
        }
    }
    for package in &packages {
        for (key, spec) in &package.manifest.dependencies {
            if unusable.contains(key.as_str()) && spec.path.is_none() {
                continue;
            }
            // What the workspace file says is unknown, which is reported already.
            if manifest.is_none() && spec.workspace.is_some() {
                continue;
            }
            let shared = manifest.as_ref().map(|manifest| (root, manifest));
            let Err(problem) = resolve_dependency(files, &package.root, key, spec, shared) else {
                continue;
            };
            // What is wrong with another package is reported once.
            let elsewhere = problem.path != package.root.join(BAML_TOML)
                && problem.path != root.join(BAML_WORKSPACE_TOML);
            if is_unreadable(&problem) {
                continue;
            }
            let reported = elsewhere
                && problems
                    .iter()
                    .chain(&dependency_problems)
                    .any(|known| known.path == problem.path);
            if !reported {
                dependency_problems.push(problem);
            }
        }
    }

    Workspace {
        root: root.to_path_buf(),
        manifest: manifest.unwrap_or_default(),
        packages,
        problems,
        dependency_problems,
        warnings,
    }
}

/// The entries in the `[dependencies]` of the workspace at `root` that no
/// package could use.
fn unusable_shared_dependencies<'a>(
    files: &dyn ProjectFiles,
    root: &Path,
    manifest: &'a WorkspaceToml,
) -> Vec<(&'a str, Problem)> {
    let path = root.join(BAML_WORKSPACE_TOML);
    manifest
        .dependencies
        .keys()
        .filter_map(|key| {
            let problem = refuse_reserved(&path, key)
                .and_then(|()| shared_dependency(root, key, root, manifest))
                .and_then(|(base, written)| dependency_folder(files, &path, key, &base, &written))
                .err()?;
            Some((key.as_str(), problem))
        })
        .collect()
}

/// What to say about the `.baml` files of the package at `root` that an ignore
/// file leaves out, if there are any.
pub fn ignored_sources(files: &dyn ProjectFiles, root: &Path) -> Option<Problem> {
    let source_root = project_source_root(root);
    let place = match locate(files, root).workspace {
        Some(top) => from_top(&top, &source_root),
        None => source_root.display().to_string(),
    };
    let ignored = files.ignored_package_files(&source_root);
    let ignored: Vec<&Path> = ignored.iter().map(PathBuf::as_path).collect();
    let it = if ignored.len() == 1 { "it" } else { "them" };
    (!ignored.is_empty()).then(|| {
        Problem::new(
            root.join(BAML_TOML),
            format!(
                "baml doesn't read {} in `{place}`, because an ignore file such as `.gitignore` leaves \
                 {it} out. Change that file if baml should read {it}.",
                counted(&source_root, &ignored),
            ),
        )
    })
}

/// The files called `name`, each with its folder.
fn named<'a>(files: &'a [PathBuf], name: &'a str) -> impl Iterator<Item = (&'a Path, &'a Path)> {
    files
        .iter()
        .filter(move |path| path.file_name() == Some(OsStr::new(name)))
        .filter_map(|path| Some((path.as_path(), path.parent()?)))
}

/// The problem with a `baml.workspace.toml` at `path`, in a `folder` of the
/// workspace at `root`.
fn nested_workspace(root: &Path, path: &Path, folder: &Path) -> Problem {
    let place = from_top(root, folder);
    Problem::new(
        path,
        format!(
            "`{place}/` is a second workspace inside `{}`, and a workspace can't contain another \
             one. Move its packages into `{APPS_DIR}/` or `{PACKAGES_DIR}/` at the top and delete \
             `{place}/{BAML_WORKSPACE_TOML}`, or move `{place}/` out of this workspace.",
            root.display()
        ),
    )
}

/// The problem with a package of the workspace at `root` whose folder is a link.
/// Dependencies lead to the folder behind it, so it would be two packages.
fn linked_package(files: &dyn ProjectFiles, root: &Path, package: &Path) -> Option<Problem> {
    let real = files.real_path(package)?;
    let expected = files
        .real_path(root)?
        .join(package.strip_prefix(root).ok()?);
    (real != expected).then(|| {
        Problem::new(
            package.join(BAML_TOML),
            format!(
                "`{}/` is a link to `{}`, and a package of a workspace has to be a folder of its \
                 own. Move the package here in place of the link. Or delete the link, and write \
                 `path = \"{1}\"` where other packages depend on it.",
                from_top(root, package),
                real.display()
            ),
        )
    })
}

/// `path` as it reads from the top of the workspace.
fn from_top(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The problem with a `baml.toml` in `folder`, which is not where the packages
/// of the workspace at `root` are.
pub fn misplaced_package(files: &dyn ProjectFiles, root: &Path, folder: &Path) -> Problem {
    let path = folder.join(BAML_TOML);
    let top = root.display();
    if folder == root {
        return Problem::new(
            &path,
            format!(
                "`{top}` has both a `{BAML_TOML}` and a `{BAML_WORKSPACE_TOML}`, but the top of a \
                 workspace is never a package. Move the package, with its `{BAML_TOML}`, into a \
                 folder in `{APPS_DIR}/` if you run or ship it, or in `{PACKAGES_DIR}/` if other \
                 packages use it."
            ),
        );
    }
    let place = from_top(root, folder);
    let outer = folder
        .ancestors()
        .skip(1)
        .take_while(|dir| *dir != root)
        .find(|dir| files.is_file(&dir.join(BAML_TOML)));
    let message = match outer {
        Some(outer) => format!(
            "`{place}/{BAML_TOML}` is inside the package `{}/`, and a package can't contain \
             another one. Delete this `{BAML_TOML}`, or move `{place}/` directly into \
             `{APPS_DIR}/` or `{PACKAGES_DIR}/` in `{top}`.",
            from_top(root, outer)
        ),
        None => format!(
            "`{place}/` is a package in the wrong place: the packages of a workspace are directly \
             inside `{APPS_DIR}/` or `{PACKAGES_DIR}/`. Move it to `{APPS_DIR}/{name}/` if you run \
             or ship it, or to `{PACKAGES_DIR}/{name}/` if other packages use it, in `{top}`.",
            name = folder.file_name().unwrap_or_default().to_string_lossy()
        ),
    };
    Problem::new(path, message)
}

/// How many files a message names before it only counts the rest.
const NAMED_FILES: usize = 5;

fn files_in_no_package(root: &Path, stray: &[&Path]) -> Problem {
    let advice = format!(
        "Move {} into a package in `{APPS_DIR}/` or `{PACKAGES_DIR}/`, or delete {0}. If baml isn't \
         meant to read {0}, such as a test fixture, add {0} to a `.gitignore` or `.ignore` file.",
        if stray.len() == 1 { "it" } else { "them" }
    );
    let message = if let [file] = stray {
        format!(
            "`{}` is in no package of the workspace `{}`, so baml would never read it. {advice}",
            from_top(root, file),
            root.display()
        )
    } else {
        format!(
            "{} `.baml` files are in no package of the workspace `{}`, so baml would never read \
             them:\n{}\n{advice}",
            stray.len(),
            root.display(),
            listed(root, stray)
        )
    };
    Problem::new(stray[0], message)
}

/// `files`, one to a line.
fn listed(root: &Path, files: &[&Path]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .take(NAMED_FILES)
        .map(|file| format!("  - {}", from_top(root, file)))
        .collect();
    if files.len() > NAMED_FILES {
        lines.push(format!("  - and {} more", files.len() - NAMED_FILES));
    }
    lines.join("\n")
}

/// `files` in a sentence: how many, and the first few.
fn counted(root: &Path, files: &[&Path]) -> String {
    let mut names: Vec<String> = files
        .iter()
        .take(NAMED_FILES)
        .map(|file| format!("`{}`", from_top(root, file)))
        .collect();
    if let [only] = names.as_slice() {
        return only.clone();
    }
    if files.len() > NAMED_FILES {
        names.push(format!("{} more", files.len() - NAMED_FILES));
    }
    format!("{} `.baml` files ({})", files.len(), names.join(", "))
}

/// One problem for each name that more than one package has.
fn shared_names(root: &Path, packages: &[Package]) -> Vec<Problem> {
    let mut by_name: BTreeMap<&str, Vec<&Package>> = BTreeMap::new();
    for package in packages {
        by_name.entry(&package.name).or_default().push(package);
    }
    by_name
        .into_iter()
        .filter(|(_, sharing)| sharing.len() > 1)
        .map(|(name, sharing)| {
            let places: Vec<String> = sharing
                .iter()
                .map(|package| format!("`{}/`", from_top(root, &package.root)))
                .collect();
            Problem::new(
                sharing[1].root.join(BAML_TOML),
                format!(
                    "{} have the same name, `{name}`, but `-p {name}` has to mean one package. \
                     Change `name` in the `{BAML_TOML}` of all but one of them.",
                    places.join(" and ")
                ),
            )
        })
        .collect()
}

/// The folder of the package that `key` names in the `[dependencies]` of the
/// package at `package`.
pub fn dependency_root(
    files: &dyn ProjectFiles,
    package: &Path,
    key: &str,
    spec: &DependencySpec,
) -> Result<PathBuf, Problem> {
    resolve_dependency(files, package, key, spec, None)
}

/// What to do so that `file` can use `name`, if that is another package of its
/// workspace that its own package doesn't depend on.
pub fn undeclared_package(files: &dyn ProjectFiles, file: &Path, name: &str) -> Option<String> {
    let location = locate(files, file);
    let (top, package) = (location.workspace?, location.package?);
    let manifest = manifest_as_written(files, &package)?;
    if manifest.dependencies.contains_key(name) {
        return None;
    }
    let shared = top.join(PACKAGES_DIR);
    let found = package_folders(files, &top).into_iter().find(|folder| {
        *folder != package
            && manifest_as_written(files, folder)
                .and_then(|manifest| manifest.package?.name)
                .is_some_and(|found| found == name)
    })?;
    if found.parent() != Some(&shared) {
        return Some(format!(
            "`{name}` is an app of this workspace, and nothing can depend on an app. Move the code \
             they share into a package in `{PACKAGES_DIR}/` and depend on that"
        ));
    }
    let leads_here = |root: &Path, key: &str, spec: &DependencySpec| {
        dependency_target(files, root, key, spec).is_some_and(|target| {
            files.real_path(&target).is_some()
                && files.real_path(&target) == files.real_path(&found)
        })
    };
    if let Some((key, _)) = manifest
        .dependencies
        .iter()
        .find(|(key, spec)| leads_here(&package, key, spec))
    {
        return Some(format!(
            "This package depends on `{name}` under the name `{key}`, so write `{key}.` instead"
        ));
    }
    let is_shared = read_manifest(
        files,
        &top.join(BAML_WORKSPACE_TOML),
        manifest::parse_workspace,
    )
    .is_ok_and(|(_, workspace)| {
        workspace
            .dependencies
            .get(name)
            .is_some_and(|spec| leads_here(&top, name, spec))
    });
    let source = if is_shared {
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

/// What to write in the manifest in `from` to lead to `package`, a folder in the
/// `packages/` of the workspace at `top`.
fn path_to_shared(top: &Path, from: &Path, package: &Path) -> Option<String> {
    let folder = package.file_name()?.to_str()?;
    Some(if from == top {
        format!("{PACKAGES_DIR}/{folder}")
    } else if from.parent() == Some(&top.join(PACKAGES_DIR)) {
        format!("../{folder}")
    } else {
        format!("../../{PACKAGES_DIR}/{folder}")
    })
}

/// The folder that a dependency is written to be in, whether anything is there
/// or not. `None` if nothing is written.
pub fn dependency_target(
    files: &dyn ProjectFiles,
    package: &Path,
    key: &str,
    spec: &DependencySpec,
) -> Option<PathBuf> {
    let (base, written) = match &spec.path {
        Some(path) => (package.to_path_buf(), path.clone()),
        None => read_shared_dependency(files, package, key).ok()?,
    };
    Some(without_dots(&base.join(written)))
}

/// [`dependency_root`], where `shared` is the top of the package's workspace
/// and what its manifest says, when that has been read.
fn resolve_dependency(
    files: &dyn ProjectFiles,
    package: &Path,
    key: &str,
    spec: &DependencySpec,
    shared: Option<(&Path, &WorkspaceToml)>,
) -> Result<PathBuf, Problem> {
    let manifest_path = package.join(BAML_TOML);
    let problem = |message: String| Problem::new(&manifest_path, message);
    refuse_reserved(&manifest_path, key)?;
    let (base, written) = match (spec.path.as_deref(), spec.workspace) {
        (Some(path), None) => (package.to_path_buf(), path.to_string()),
        (None, Some(true)) => match shared {
            Some((top, workspace)) => shared_dependency(package, key, top, workspace)?,
            None => read_shared_dependency(files, package, key)?,
        },
        _ => {
            return Err(problem(format!(
                "dependency `{key}` in `{}` needs either a `path` or `workspace = true`, and not \
                 both: `{key} = {{ path = \"../{key}\" }}` or `{key} = {{ workspace = true }}`.",
                manifest_path.display()
            )));
        }
    };
    dependency_folder(files, &manifest_path, key, &base, &written)
}

fn refuse_reserved(manifest_path: &Path, key: &str) -> Result<(), Problem> {
    if why_refused(key, Position::Dependency).is_none() {
        return Ok(());
    }
    Err(Problem::new(
        manifest_path,
        format!(
            "dependency name `{key}` in `{}` is reserved",
            manifest_path.display()
        ),
    ))
}

/// The folder that `written`, the path of `key` in `manifest_path`, leads to
/// from `base`, if a package can depend on it.
fn dependency_folder(
    files: &dyn ProjectFiles,
    manifest_path: &Path,
    key: &str,
    base: &Path,
    written: &str,
) -> Result<PathBuf, Problem> {
    let problem = |message: String| Problem::new(manifest_path, message);
    let joined = base.join(written);
    let Some(found) = files.real_path(&joined) else {
        let advice = || {
            let top = locate(files, base).workspace?;
            let folder = top.join(PACKAGES_DIR).join(key);
            if !files.is_file(&folder.join(BAML_TOML)) {
                return None;
            }
            let path = path_to_shared(&top, base, &folder)?;
            Some(format!(". Did you mean `path = \"{path}\"`?"))
        };
        return Err(problem(format!(
            "dependency `{key}` in `{}` has the path `{written}` (resolved to `{}`), which does \
             not exist{}",
            manifest_path.display(),
            joined.display(),
            advice().unwrap_or_default()
        )));
    };
    if !files.is_dir(&found) {
        return Err(problem(format!(
            "dependency `{key}` in `{}` has the path `{}`, which is not a directory",
            manifest_path.display(),
            found.display()
        )));
    }
    let top = locate(files, &found).workspace;
    if let Some(top) = &top
        && !files.is_file(&found.join(BAML_TOML))
        && ![APPS_DIR, PACKAGES_DIR]
            .iter()
            .any(|folder| found.parent() == Some(&top.join(folder)))
    {
        return Err(problem(format!(
            "dependency `{key}` in `{}` leads to `{}/`, which is not a package. The packages that \
             others can use are directly inside `{PACKAGES_DIR}/`. Create one there with \
             `baml new <NAME>`, move the BAML files into it, and change the `path`.",
            manifest_path.display(),
            from_top(top, &found)
        )));
    }
    if top.is_some() && !files.is_file(&found.join(BAML_TOML)) {
        let missing = missing_manifest(files, &found, &[]);
        return Err(Problem {
            message: format!("dependency `{key}` can't be loaded: {missing}"),
            ..missing
        });
    }
    // In its own workspace, the check of the layout says so.
    if let Some(top) = &top
        && locate(files, base).workspace.as_ref() != Some(top)
        && found.parent() != Some(&top.join(APPS_DIR))
        && found.parent() != Some(&top.join(PACKAGES_DIR))
    {
        return Err(problem(format!(
            "dependency `{key}` in `{}` can't be loaded: {}",
            manifest_path.display(),
            misplaced_package(files, top, &found)
        )));
    }
    if top.is_some_and(|top| found.parent() == Some(&top.join(APPS_DIR))) {
        return Err(problem(format!(
            "dependency `{key}` in `{}` is an app (`{}`), and nothing can depend on an app. Move \
             the code they share into a package in `{PACKAGES_DIR}/` and depend on that.",
            manifest_path.display(),
            found.display()
        )));
    }
    Ok(found)
}

/// What `key = { workspace = true }` in the package at `package` stands for:
/// the top of its workspace and the path written there.
fn read_shared_dependency(
    files: &dyn ProjectFiles,
    package: &Path,
    key: &str,
) -> Result<(PathBuf, String), Problem> {
    let Some(top) = locate(files, package).workspace else {
        let manifest_path = package.join(BAML_TOML);
        return Err(Problem::new(
            &manifest_path,
            format!(
                "dependency `{key}` in `{}` has `workspace = true`, but the package is in no \
                 workspace. Write the path: `{key} = {{ path = \"../{key}\" }}`.",
                manifest_path.display()
            ),
        ));
    };
    let path = top.join(BAML_WORKSPACE_TOML);
    let (_, workspace) = read_manifest(files, &path, manifest::parse_workspace)
        .map_err(|mut found| found.0.remove(0))?;
    shared_dependency(package, key, &top, &workspace)
}

/// [`read_shared_dependency`] in a workspace that has been read.
fn shared_dependency(
    package: &Path,
    key: &str,
    top: &Path,
    workspace: &WorkspaceToml,
) -> Result<(PathBuf, String), Problem> {
    let manifest_path = package.join(BAML_TOML);
    let path = top.join(BAML_WORKSPACE_TOML);
    let example = format!("`{key} = {{ path = \"{PACKAGES_DIR}/{key}\" }}`");
    match workspace.dependencies.get(key) {
        Some(DependencySpec {
            path: Some(written),
            workspace: None,
            ..
        }) => Ok((top.to_path_buf(), written.clone())),
        Some(_) => Err(Problem::new(
            &path,
            format!(
                "dependency `{key}` in `{}` needs a `path` from the top of the workspace, such as \
                 {example}.",
                path.display()
            ),
        )),
        None => Err(Problem::new(
            &path,
            format!(
                "dependency `{key}` in `{}` has `workspace = true`, but `{}` has no `{key}` in its \
                 `[dependencies]`. Add it there, such as {example}.",
                manifest_path.display(),
                path.display()
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::MAIN_SEPARATOR};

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
            let error = load_package(&NativeFiles, &self.root().join(root)).unwrap_err();
            self.relative(&error.to_string())
        }

        fn problems(&self) -> Vec<String> {
            let workspace = load_workspace(&NativeFiles, &self.root());
            workspace
                .problems
                .iter()
                .chain(&workspace.dependency_problems)
                .map(|problem| self.relative(&problem.message))
                .collect()
        }

        /// The one problem with the workspace.
        fn problem(&self) -> String {
            let mut problems = self.problems();
            assert_eq!(problems.len(), 1, "{problems:#?}");
            problems.remove(0)
        }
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
        let package = load_package(&NativeFiles, &project.root()).unwrap();
        assert_eq!(package.name, "my_app");
    }

    #[test]
    fn outside_a_workspace_a_package_needs_no_manifest() {
        let project = Project::new(&[("My-Shop/baml_src/a.baml", "")]);
        let root = project.root().join("My-Shop");
        let package = load_package(&NativeFiles, &root).unwrap();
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
            let problem = missing_manifest(&NativeFiles, &project.root().join(root), &[]);
            project.relative(&problem.message)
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
        let workspace = load_workspace(&NativeFiles, &project.root());
        assert_eq!(workspace.problems, []);
        let names: Vec<_> = workspace.packages.iter().map(|p| p.name.as_str()).collect();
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
            load_workspace(&NativeFiles, &project.root().join("inner")).problems,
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
        let workspace = load_workspace(&NativeFiles, &project.root());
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
            let workspace = load_workspace(&NativeFiles, &project.root());
            assert_eq!(workspace.problems, []);
            assert_eq!(workspace.dependency_problems, []);
            let search = &workspace.packages[2];
            let (key, spec) = search.manifest.dependencies.first().unwrap();
            assert_eq!(
                dependency_root(&NativeFiles, &search.root, key, spec),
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
                "needs a `path` from the top",
            ),
            (
                "",
                "auth = {}",
                "needs either a `path` or `workspace = true`",
            ),
            ("", "auth = { workspace = false }", "needs either a `path`"),
            (
                "",
                "auth = { path = \"../auth\", workspace = true }",
                "and not both",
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
        let alone = Project::new(&[("baml.toml", "")]);
        let spec = manifest::parse("[dependencies]\nauth = { workspace = true }").unwrap();
        let problem = dependency_root(
            &NativeFiles,
            &alone.root(),
            "auth",
            &spec.dependencies["auth"],
        )
        .unwrap_err();
        assert!(problem.message.contains("is in no workspace"), "{problem}");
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
            ("app/baml.toml", &named("app")),
        ]);
        let spec =
            manifest::parse("[dependencies]\nlib = { path = \"../other/tools/lib\" }").unwrap();
        let app = project.root().join("app");
        let problem =
            dependency_root(&NativeFiles, &app, "lib", &spec.dependencies["lib"]).unwrap_err();
        assert!(problem.message.contains("in the wrong place"), "{problem}");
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
        let workspace = load_workspace(&NativeFiles, &project.root());
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        let [warning] = workspace.warnings.as_slice() else {
            panic!("{:?}", workspace.warnings);
        };
        assert_eq!(
            warning.message,
            "baml doesn't read `packages/auth/extra.baml`, because a package's BAML files are in \
             its `baml_src/`. Move it into `packages/auth/baml_src/`."
        );
        let auth = project.root().join("packages/auth");
        let ignored = ignored_sources(&NativeFiles, &auth).unwrap().message;
        assert!(ignored.contains("`env/b.baml`"), "{ignored}");
        for index in 0..7 {
            project.write(&format!("packages/auth/baml_src/env/{index}.baml"), "");
        }
        let ignored = ignored_sources(&NativeFiles, &auth).unwrap().message;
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
            ("packages/app/baml.toml", ""),
            ("packages/auth/baml_src/a.baml", ""),
        ]);
        let spec = manifest::parse("[dependencies]\nid = { path = \"../auth\" }").unwrap();
        let app = project.root().join("packages/app");
        let found = || dependency_root(&NativeFiles, &app, "id", &spec.dependencies["id"]);
        assert_eq!(found(), Ok(project.root().join("packages/auth")));
        project.write("baml.workspace.toml", "");
        let message = project.relative(&found().unwrap_err().message);
        assert!(
            message
                .starts_with("dependency `id` can't be loaded: `packages/auth` has no `baml.toml`"),
            "{message}"
        );
    }
}
