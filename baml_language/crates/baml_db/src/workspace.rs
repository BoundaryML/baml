//! Which package a path belongs to, where that package's files are, and how
//! the packages of a workspace are laid out.
//!
//! A package is a folder with a `baml.toml`. A workspace is a folder with a
//! `baml.workspace.toml`; its packages are the folders directly inside its
//! `apps/` and `packages/` that have a `baml.toml`, and no `.baml` file in it
//! may be outside a package. Every host asks the same functions through
//! [`ProjectFiles`], so the CLI, the language server and the browser agree.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fmt, io,
    path::{Component, Path, PathBuf},
};

pub use baml_parser::names::package_name_like;
use baml_parser::names::{Position, why_refused};
use baml_project_root::{BAML_SRC_DIR, BAML_TOML, BAML_WORKSPACE_TOML};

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
    /// The folders directly in `dir`, sorted.
    fn folders_in(&self, dir: &Path) -> Vec<PathBuf>;
    /// Every [project file](is_project_file) below `dir`, sorted, without
    /// those the host ignores.
    fn project_files_below(&self, dir: &Path) -> Vec<PathBuf>;
    /// The `.baml` files of the package whose source folder is `dir`, sorted.
    fn package_files(&self, dir: &Path) -> Vec<PathBuf>;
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

    fn folders_in(&self, dir: &Path) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        folders
    }

    fn project_files_below(&self, dir: &Path) -> Vec<PathBuf> {
        crate::discovery::project_files_below(dir)
    }

    fn package_files(&self, dir: &Path) -> Vec<PathBuf> {
        crate::discover_baml_files(dir)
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

    fn folders_in(&self, dir: &Path) -> Vec<PathBuf> {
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
        folders
    }

    fn project_files_below(&self, dir: &Path) -> Vec<PathBuf> {
        self.0
            .keys()
            .filter(|file| file.starts_with(dir) && is_project_file(file))
            .cloned()
            .collect()
    }

    fn package_files(&self, dir: &Path) -> Vec<PathBuf> {
        let in_inner_package = |file: &Path| {
            file.ancestors()
                .skip(1)
                .take_while(|folder| *folder != dir)
                .any(|folder| self.is_file(&folder.join(BAML_TOML)))
        };
        self.project_files_below(dir)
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
/// counts, and a package around a workspace is not a part of it.
pub fn locate(files: &dyn ProjectFiles, path: &Path) -> Location {
    let nearest = |name: &str| {
        path.ancestors()
            .find(|dir| files.is_file(&dir.join(name)))
            .map(Path::to_path_buf)
    };
    let workspace = nearest(BAML_WORKSPACE_TOML);
    let package = nearest(BAML_TOML).filter(|package| {
        workspace
            .as_ref()
            .is_none_or(|workspace| package.starts_with(workspace))
    });
    Location { workspace, package }
}

/// A package whose manifest has been read.
#[derive(Debug)]
pub struct Package {
    /// The folder with its `baml.toml`.
    pub root: PathBuf,
    /// The text of its `baml.toml`.
    pub text: String,
    pub manifest: BamlToml,
    /// `[package].name`.
    pub name: String,
    /// The folder its `.baml` files are in, relative to `root`; empty for
    /// `root` itself.
    pub src: PathBuf,
}

impl Package {
    /// The folder its `.baml` files are in.
    pub fn source_root(&self) -> PathBuf {
        source_root(&self.root, &self.src)
    }
}

/// `root`/`src`, without the trailing separator that joining an empty path
/// adds.
pub fn source_root(root: &Path, src: &Path) -> PathBuf {
    root.components().chain(src.components()).collect()
}

/// Read the package at `root` and check its name and its `src`, reporting
/// everything wrong with the two at once.
pub fn load_package(files: &dyn ProjectFiles, root: &Path) -> Result<Package, Problems> {
    let path = root.join(BAML_TOML);
    let (text, manifest) = read_manifest(files, &path, manifest::parse)?;
    if let Err(error) = manifest::reject_stdlib_only_tables(&manifest, &path) {
        return Err(Problems(vec![Problem::new(path, error.to_string())]));
    }

    let mut reasons = Vec::new();
    let mut lines = Vec::new();
    let name = checked_name(&manifest).unwrap_or_else(|reason| {
        reasons.push(reason);
        let name = suggested_name(root, &manifest);
        lines.push(format!("name = \"{name}\""));
        name
    });
    let src = source_folder(files, root, &manifest).unwrap_or_else(|refused| {
        reasons.push(refused.reason);
        lines.extend(refused.line);
        PathBuf::new()
    });
    if reasons.is_empty() {
        return Ok(Package {
            root: root.to_path_buf(),
            text,
            manifest,
            name,
            src,
        });
    }

    let mut message = format!("`{}` has to change:\n", path.display());
    for reason in reasons {
        message.push_str(&format!("  - {reason}\n"));
    }
    if !lines.is_empty() {
        let table = if manifest.package.is_some() {
            message.push_str("Set this in its `[package]` table:\n");
            ""
        } else {
            message.push_str("Add this to it:\n");
            "\n    [package]"
        };
        message.push_str(&format!("{table}\n    {}", lines.join("\n    ")));
    }
    Err(Problems(vec![Problem::new(path, message.trim_end())]))
}

/// The manifest of the package at `root` and its source folder, as well as they
/// can be told when [`load_package`] refuses it. `None` if the manifest can't
/// be read.
pub fn manifest_as_written(files: &dyn ProjectFiles, root: &Path) -> Option<(BamlToml, PathBuf)> {
    let (_, manifest) = read_manifest(files, &root.join(BAML_TOML), manifest::parse).ok()?;
    let src = source_folder(files, root, &manifest).unwrap_or_else(|_| {
        let baml_src = PathBuf::from(BAML_SRC_DIR);
        if files.is_dir(&root.join(&baml_src)) {
            baml_src
        } else {
            PathBuf::new()
        }
    });
    Some((manifest, src))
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
    why_refused(name, Position::Package).map(|reason| reason.to_string())
}

/// The package name for the folder at `root`.
pub fn name_for_folder(root: &Path) -> String {
    package_name_like(&root.file_name().unwrap_or_default().to_string_lossy())
}

/// Why a package's source folder can't be used.
pub struct RefusedSource {
    pub reason: String,
    /// The line of `[package]` that would fix it, where there is one.
    pub line: Option<String>,
}

/// The folder the `.baml` files of the package at `root` are in, relative to
/// `root`; empty for `root` itself.
pub fn source_folder(
    files: &dyn ProjectFiles,
    root: &Path,
    manifest: &BamlToml,
) -> Result<PathBuf, RefusedSource> {
    let has_baml_src = files.is_dir(&root.join(BAML_SRC_DIR))
        && !files.is_file(&root.join(BAML_SRC_DIR).join(BAML_TOML));
    let offer = || has_baml_src.then(|| format!("src = \"{BAML_SRC_DIR}\""));
    let written = manifest
        .package
        .as_ref()
        .and_then(|package| package.src.as_deref());

    let src = match written {
        None => PathBuf::new(),
        Some(written) => {
            let Some(lexical) = inside(Path::new(written)).filter(|_| !written.is_empty()) else {
                return Err(RefusedSource {
                    reason: format!(
                        "`src = \"{written}\"` is not a folder inside the package. `src` is \
                         relative to `baml.toml`, and `\".\"` is the package's own folder."
                    ),
                    line: offer(),
                });
            };
            if !files.is_dir(&source_root(root, &lexical)) {
                return Err(RefusedSource {
                    reason: format!(
                        "`src = \"{written}\"` names a folder that doesn't exist. Create it, or \
                         set `src` to the folder your `.baml` files are in."
                    ),
                    line: offer(),
                });
            }
            let real = files
                .real_path(root)
                .zip(files.real_path(&source_root(root, &lexical)));
            match real {
                Some((real_root, real_src)) => match real_src.strip_prefix(&real_root) {
                    Ok(src) => src.to_path_buf(),
                    Err(_) => {
                        return Err(RefusedSource {
                            reason: format!(
                                "`src = \"{written}\"` is a link to a folder outside the package, \
                                 `{}`.",
                                real_src.display()
                            ),
                            line: offer(),
                        });
                    }
                },
                None => lexical,
            }
        }
    };
    if has_baml_src && !src.starts_with(BAML_SRC_DIR) {
        return Err(RefusedSource {
            reason: format!(
                "The package has a `{BAML_SRC_DIR}/` folder that `src` doesn't name. Name it, or \
                 rename the folder if your `.baml` files aren't in it."
            ),
            line: offer(),
        });
    }
    Ok(src)
}

/// `path` without `.` and `..`, or `None` if it leaves the folder it starts
/// from.
fn inside(path: &Path) -> Option<PathBuf> {
    let mut inside = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => inside.push(name),
            Component::CurDir => {}
            Component::ParentDir if inside.pop() => {}
            _ => return None,
        }
    }
    Some(inside)
}

/// The problem with a folder that has BAML files but no `baml.toml`, with the
/// whole file to create.
pub fn missing_manifest(files: &dyn ProjectFiles, root: &Path) -> Problem {
    let path = root.join(BAML_TOML);
    let src = if files.is_dir(&root.join(BAML_SRC_DIR)) {
        format!("\n    src = \"{BAML_SRC_DIR}\"")
    } else {
        String::new()
    };
    let message = format!(
        "`{}` has no `{BAML_TOML}`, which every BAML package needs. Create `{}` with:\n\n    \
         [package]\n    name = \"{}\"{src}",
        root.display(),
        path.display(),
        name_for_folder(root),
    );
    Problem::new(path, message)
}

/// The package that `folder` is in or is, when it only lacks its `baml.toml`:
/// the folder around the nearest `baml_src/`, or `folder` itself if it
/// `is_package`. Only for a folder in no package and no workspace.
pub fn package_without_manifest(
    files: &dyn ProjectFiles,
    folder: &Path,
    is_package: bool,
) -> Option<Problem> {
    folder
        .ancestors()
        .find(|dir| files.is_dir(&dir.join(BAML_SRC_DIR)))
        .or_else(|| is_package.then_some(folder))
        .map(|root| missing_manifest(files, root))
}

/// A workspace and its packages.
#[derive(Debug)]
pub struct Workspace {
    /// The folder with its `baml.workspace.toml`.
    pub root: PathBuf,
    pub manifest: WorkspaceToml,
    /// The packages that could be read, by folder.
    pub packages: Vec<Package>,
    /// Everything that has to change before all of it can be loaded.
    pub problems: Vec<Problem>,
}

/// The folders of the packages of the workspace at `root`.
pub fn package_folders(files: &dyn ProjectFiles, root: &Path) -> Vec<PathBuf> {
    [APPS_DIR, PACKAGES_DIR]
        .into_iter()
        .flat_map(|folder| files.folders_in(&root.join(folder)))
        .filter(|folder| files.is_file(&folder.join(BAML_TOML)))
        .collect()
}

/// Read the workspace at `root` and check its layout.
pub fn load_workspace(files: &dyn ProjectFiles, root: &Path) -> Workspace {
    let mut problems = Vec::new();
    let manifest = read_manifest(
        files,
        &root.join(BAML_WORKSPACE_TOML),
        manifest::parse_workspace,
    )
    .map_or_else(
        |found| {
            problems.extend(found.0);
            WorkspaceToml::default()
        },
        |(_, manifest)| manifest,
    );

    let package_roots = package_folders(files, root);

    let found = files.project_files_below(root);
    let mut misplaced = Vec::new();
    for path in &found {
        let folder = path.parent().unwrap_or(root);
        if path.file_name() == Some(OsStr::new(BAML_TOML))
            && !package_roots.iter().any(|package| package == folder)
        {
            problems.push(misplaced_package(files, root, folder));
            misplaced.push(folder);
        }
    }
    let mut stray: Vec<&Path> = found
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
    for folder in [APPS_DIR, PACKAGES_DIR]
        .into_iter()
        .flat_map(|folder| files.folders_in(&root.join(folder)))
    {
        let count = stray.len();
        stray.retain(|path| !path.starts_with(&folder));
        if stray.len() < count {
            problems.push(missing_manifest(files, &folder));
        }
    }
    if !stray.is_empty() {
        problems.push(files_in_no_package(root, &stray));
    }

    let mut packages = Vec::new();
    for package_root in &package_roots {
        match load_package(files, package_root) {
            Ok(package) => packages.push(package),
            Err(found) => problems.extend(found.0),
        }
    }
    problems.extend(shared_names(root, &packages));
    for package in &packages {
        for (key, spec) in &package.manifest.dependencies {
            let Err(problem) = dependency_root(files, &package.root, key, spec) else {
                continue;
            };
            // What is wrong with another package is reported once.
            let elsewhere = problem.path != package.root.join(BAML_TOML)
                && problem.path != root.join(BAML_WORKSPACE_TOML);
            let reported = elsewhere
                && problems
                    .iter()
                    .any(|known: &Problem| known.path == problem.path);
            if !reported {
                problems.push(problem);
            }
        }
    }

    Workspace {
        root: root.to_path_buf(),
        manifest,
        packages,
        problems,
    }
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
    let nested = folder
        .ancestors()
        .take_while(|dir| *dir != root)
        .find(|dir| files.is_file(&dir.join(BAML_WORKSPACE_TOML)));
    let message = match (nested, outer) {
        (Some(nested), _) => format!(
            "`{place}/` is a package in the wrong place: it belongs to a second workspace, `{}/`, \
             inside `{top}`, and a workspace can't contain another one. Move its packages into \
             `{APPS_DIR}/` or `{PACKAGES_DIR}/` at the top and delete its `{BAML_WORKSPACE_TOML}`, \
             or move it out of this workspace.",
            from_top(root, nested)
        ),
        (None, Some(outer)) => format!(
            "`{place}/{BAML_TOML}` is inside the package `{}/`, where every folder is already a \
             namespace. Delete this `{BAML_TOML}`, or move `{place}/` directly into \
             `{APPS_DIR}/` or `{PACKAGES_DIR}/` in `{top}`.",
            from_top(root, outer)
        ),
        (None, None) => format!(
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
        "Move {} into a package in `{APPS_DIR}/` or `{PACKAGES_DIR}/`, or delete {0}.",
        if stray.len() == 1 { "it" } else { "them" }
    );
    let message = if let [file] = stray {
        format!(
            "`{}` is in no package of the workspace `{}`, so baml would never read it. {advice}",
            from_top(root, file),
            root.display()
        )
    } else {
        let mut message = format!(
            "{} `.baml` files are in no package of the workspace `{}`, so baml would never read \
             them:\n",
            stray.len(),
            root.display()
        );
        for file in stray.iter().take(NAMED_FILES) {
            message.push_str(&format!("  - {}\n", from_top(root, file)));
        }
        if stray.len() > NAMED_FILES {
            message.push_str(&format!("  - and {} more\n", stray.len() - NAMED_FILES));
        }
        message + &advice
    };
    Problem::new(stray[0], message)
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
    let manifest_path = package.join(BAML_TOML);
    let problem = |message: String| Problem::new(&manifest_path, message);
    if why_refused(key, Position::Dependency).is_some() {
        return Err(problem(format!(
            "dependency name `{key}` in `{}` is reserved",
            manifest_path.display()
        )));
    }

    let (base, written) = match (spec.path.as_deref(), spec.workspace) {
        (Some(path), None) => (package.to_path_buf(), path.to_string()),
        (None, Some(true)) => shared_dependency(files, package, key)?,
        _ => {
            return Err(problem(format!(
                "dependency `{key}` in `{}` needs either a `path` or `workspace = true`, and not \
                 both: `{key} = {{ path = \"../{key}\" }}` or `{key} = {{ workspace = true }}`.",
                manifest_path.display()
            )));
        }
    };
    let joined = base.join(&written);
    let Some(found) = files.real_path(&joined) else {
        return Err(problem(format!(
            "dependency `{key}` path `{written}` (resolved to `{}`) does not exist",
            joined.display()
        )));
    };
    if !files.is_dir(&found) {
        return Err(problem(format!(
            "dependency `{key}` path `{}` is not a directory",
            found.display()
        )));
    }
    if !files.is_file(&found.join(BAML_TOML)) {
        let missing = missing_manifest(files, &found);
        return Err(Problem {
            message: format!("dependency `{key}` can't be loaded: {missing}"),
            ..missing
        });
    }
    let top = locate(files, &found).workspace;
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
fn shared_dependency(
    files: &dyn ProjectFiles,
    package: &Path,
    key: &str,
) -> Result<(PathBuf, String), Problem> {
    let manifest_path = package.join(BAML_TOML);
    let Some(top) = locate(files, package).workspace else {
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
    let example = format!("`{key} = {{ path = \"{PACKAGES_DIR}/{key}\" }}`");
    match workspace.dependencies.get(key) {
        Some(DependencySpec {
            path: Some(written),
            workspace: None,
            ..
        }) => Ok((top, written.clone())),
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
        fn new(files: &[(&str, &str)]) -> Self {
            let project = Self(tempfile::tempdir().unwrap());
            for (path, text) in files {
                project.write(path, text);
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
            load_workspace(&NativeFiles, &self.root())
                .problems
                .iter()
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
    fn sources_are_in_the_package_folder_unless_src_names_another() {
        for (line, src) in [
            ("", ""),
            ("src = \".\"", ""),
            ("src = \"./\"", ""),
            ("src = \"code\"", "code"),
            ("src = \"./code/inner/\"", "code/inner"),
            ("src = \"code/../code\"", "code"),
        ] {
            let project = Project::new(&[
                ("baml.toml", &(named("shop") + line)),
                ("code/inner/a.baml", ""),
            ]);
            let package = load_package(&NativeFiles, &project.root()).unwrap();
            assert_eq!(package.src, Path::new(src), "{line}");
            assert_eq!(
                package.source_root(),
                source_root(&project.root(), Path::new(src))
            );
        }
    }

    #[test]
    fn src_has_to_exist_inside_the_package() {
        for src in ["", "..", "../other", "a/../..", "/tmp"] {
            let project =
                Project::new(&[("baml.toml", &format!("{}src = \"{src}\"\n", named("shop")))]);
            let error = project.package_error("");
            assert!(error.contains("not a folder inside the package"), "{error}");
        }
        let project = Project::new(&[("baml.toml", &(named("shop") + "src = \"code\"\n"))]);
        let error = project.package_error("");
        assert!(error.contains("doesn't exist"), "{error}");
        // A file is no folder.
        project.write("code", "");
        assert!(project.package_error("").contains("doesn't exist"));
    }

    #[test]
    #[cfg(unix)]
    fn src_can_not_be_a_link_out_of_the_package() {
        let project = Project::new(&[
            ("shop/baml.toml", &(named("shop") + "src = \"code\"\n")),
            ("other/a.baml", ""),
        ]);
        std::os::unix::fs::symlink(
            project.root().join("other"),
            project.root().join("shop/code"),
        )
        .unwrap();
        let error = project.package_error("shop");
        assert!(error.contains("a link to a folder outside"), "{error}");
    }

    #[test]
    fn a_name_and_a_baml_src_are_reported_together_with_the_lines_to_write() {
        let project = Project::new(&[
            ("baml.toml", "[package]\nname = \"my-app\"\n"),
            ("baml_src/main.baml", ""),
        ]);
        assert_eq!(
            project.package_error(""),
            "`baml.toml` has to change:\n  \
             - `my-app` can't be a package name: a package name has only lowercase letters, \
             digits and `_`, and doesn't start with a digit.\n  \
             - The package has a `baml_src/` folder that `src` doesn't name. Name it, or rename \
             the folder if your `.baml` files aren't in it.\n\
             Set this in its `[package]` table:\n\n    \
             name = \"my_app\"\n    \
             src = \"baml_src\""
        );
        project.write(
            "baml.toml",
            "[package]\nname = \"my_app\"\nsrc = \"baml_src\"\n",
        );
        load_package(&NativeFiles, &project.root()).unwrap();
    }

    #[test]
    fn a_baml_src_is_fine_when_the_sources_are_in_it_or_it_is_a_package() {
        let project = Project::new(&[
            ("baml.toml", &(named("shop") + "src = \"baml_src/code\"\n")),
            ("baml_src/code/a.baml", ""),
        ]);
        load_package(&NativeFiles, &project.root()).unwrap();
        let project = Project::new(&[
            ("baml.toml", &named("shop")),
            ("baml_src/baml.toml", &named("inner")),
        ]);
        load_package(&NativeFiles, &project.root()).unwrap();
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
            let problem = missing_manifest(&NativeFiles, &project.root().join(root));
            project.relative(&problem.message)
        };
        assert_eq!(
            missing("my-shop"),
            "`my-shop` has no `baml.toml`, which every BAML package needs. Create \
             `my-shop/baml.toml` with:\n\n    [package]\n    name = \"my_shop\"\n    \
             src = \"baml_src\""
        );
        assert!(missing("flat").ends_with("    name = \"flat\""));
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
        ]);
        let problem = project.problem();
        assert!(
            problem.contains("a second workspace, `inner/`"),
            "{problem}"
        );
        assert_eq!(
            load_workspace(&NativeFiles, &project.root().join("inner")).problems,
            []
        );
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
    fn a_dependency_needs_a_manifest() {
        let project = Project::new(&[("app/baml.toml", ""), ("auth/baml_src/a.baml", "")]);
        let spec = manifest::parse("[dependencies]\nid = { path = \"../auth\" }").unwrap();
        let problem = dependency_root(
            &NativeFiles,
            &project.root().join("app"),
            "id",
            &spec.dependencies["id"],
        )
        .unwrap_err();
        let message = project.relative(&problem.message);
        assert!(
            message.starts_with("dependency `id` can't be loaded: `auth` has no `baml.toml`"),
            "{message}"
        );
        assert!(message.ends_with("src = \"baml_src\""), "{message}");
    }
}
