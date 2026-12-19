//! What can be wrong with the files of a project, and the words for it.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use baml_project_root::{BAML_SRC_DIR, BAML_TOML, BAML_WORKSPACE_TOML, project_source_root};

use super::{APPS_DIR, PACKAGES_DIR, name_for_folder};

/// Something about a project's files that has to change before it can be
/// loaded, or that looks like a mistake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file or folder to change.
    pub path: PathBuf,
    pub kind: ProblemKind,
}

/// What is wrong with [`Problem::path`]. `top` is the folder of a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemKind {
    /// It can't be looked in.
    Unreadable { why: String },
    /// The manifest can't be used at all.
    Manifest { why: String },
    /// The package has no `baml_src/`.
    NoSourceFolder { root: PathBuf },
    /// The package has no usable name.
    Name {
        reason: String,
        suggestion: String,
        has_table: bool,
    },
    /// A folder for a package has no `baml.toml`. `files` are its BAML files.
    NoManifest {
        root: PathBuf,
        files: Vec<PathBuf>,
        has_source_folder: bool,
    },
    /// A package is where no package of a workspace can be; `outer` is the
    /// package it is in, if any.
    Misplaced {
        top: PathBuf,
        root: PathBuf,
        outer: Option<PathBuf>,
    },
    /// A package of a workspace is a link to `target`.
    Linked {
        top: PathBuf,
        root: PathBuf,
        target: PathBuf,
    },
    /// The workspace has another one inside it, in `inner`.
    NestedWorkspace { top: PathBuf, inner: PathBuf },
    /// BAML files are in no package.
    InNoPackage { top: PathBuf, files: Vec<PathBuf> },
    /// The packages at `roots` have the same name.
    SharedName {
        top: PathBuf,
        name: String,
        roots: Vec<PathBuf>,
    },
    /// BAML files of a package are outside its `baml_src/`.
    OutsideSources {
        top: PathBuf,
        root: PathBuf,
        files: Vec<PathBuf>,
    },
    /// An ignore file leaves out BAML files of the package at `root`.
    Ignored {
        top: Option<PathBuf>,
        root: PathBuf,
        files: Vec<PathBuf>,
    },
    /// The entry `key` in `[dependencies]` can't be used.
    Dependency { key: String, fault: Fault },
}

/// Why an entry in `[dependencies]` can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    Reserved,
    /// It does not say where the package is in one of the ways an entry can.
    NoSource,
    /// Its `package` and `version` do not say what is wanted.
    Wanted(baml_packages::InvalidWanted),
    /// The lockfile `lock` has no version that `wanted` accepts.
    NotLocked {
        wanted: Box<baml_packages::Wanted>,
        lock: PathBuf,
    },
    /// The lockfile `lock` cannot be read.
    Lock {
        lock: PathBuf,
        why: String,
    },
    /// The source of the locked version `id` is not at `folder`, where this
    /// machine unpacks it.
    NotDownloaded {
        id: Box<baml_packages::PackageId>,
        folder: PathBuf,
    },
    /// This host has nowhere to unpack the packages of a registry.
    NoStore(Box<baml_packages::Wanted>),
    /// It has `workspace = true`, and the package is in no workspace.
    InNoWorkspace,
    /// The package with the manifest `used_in` has `workspace = true`, and the
    /// workspace doesn't share `key`.
    NotShared {
        used_in: PathBuf,
    },
    /// The workspace shares `key` and its entry says `workspace = true`.
    SharedWithoutPath,
    /// Nothing is there. `instead` is a `path` that leads to a package.
    NotFound {
        written: String,
        resolved: PathBuf,
        instead: Option<String>,
    },
    NotAFolder(PathBuf),
    /// A folder of the workspace at `top` that can't hold a package.
    NotAPackage {
        top: PathBuf,
        folder: PathBuf,
    },
    App(PathBuf),
    /// What it leads to has no `baml.toml`.
    NoManifest(Box<Problem>),
    Misplaced(Box<Problem>),
}

impl Problem {
    pub(super) fn new(path: impl Into<PathBuf>, kind: ProblemKind) -> Self {
        let path = path.into();
        Self { path, kind }
    }

    pub(super) fn dependency(manifest: &Path, key: &str, fault: Fault) -> Self {
        let path = match &fault {
            Fault::NoManifest(missing) => missing.path.clone(),
            _ => manifest.to_path_buf(),
        };
        let key = key.to_string();
        Self::new(path, ProblemKind::Dependency { key, fault })
    }

    /// Whether this is about a package that `known` already says can't be read.
    pub(super) fn is_explained_by(&self, known: &Self) -> bool {
        let ProblemKind::Dependency {
            fault: Fault::NoManifest(missing),
            ..
        } = &self.kind
        else {
            return false;
        };
        known.path == missing.path || Some(known.path.as_path()) == missing.path.parent()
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

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = self.path.display();
        match &self.kind {
            ProblemKind::Unreadable { why } => write!(
                f,
                "can't look for BAML files in {why}\nMake it readable, or add it to a \
                 `.gitignore` or an `.ignore` file if it has no BAML files."
            ),
            ProblemKind::Manifest { why } => f.write_str(why),
            ProblemKind::NoSourceFolder { root } => write!(
                f,
                "`{}` has no `{BAML_SRC_DIR}/` folder, which a project's BAML files have to be \
                 in.\nCreate `{}/` and move the `.baml` files into it.",
                root.display(),
                project_source_root(root).display()
            ),
            ProblemKind::Name {
                reason,
                suggestion,
                has_table,
            } => {
                let table = if *has_table {
                    "Set this in its `[package]` table:\n\n"
                } else {
                    "Add this to it:\n\n    [package]\n"
                };
                write!(
                    f,
                    "`{path}` has to change: {reason}\n{table}    name = \"{suggestion}\""
                )
            }
            ProblemKind::NoManifest {
                root,
                files,
                has_source_folder,
            } => {
                write!(
                    f,
                    "`{}` has no `{BAML_TOML}`, which every package of a workspace needs. Create \
                     `{path}` with:\n\n    [package]\n    name = \"{}\"",
                    root.display(),
                    name_for_folder(root)
                )?;
                if !has_source_folder {
                    let sources = project_source_root(root);
                    let sources = sources.display();
                    write!(f, "\n\nand move its `.baml` files into `{sources}/`.")?;
                }
                if !files.is_empty() {
                    write!(
                        f,
                        "\n\nIf the folder isn't meant to be a BAML package, move {} into one, or \
                         delete {}.",
                        counted(root, files),
                        it(files)
                    )?;
                }
                Ok(())
            }
            ProblemKind::Misplaced { top, root, .. } if root == top => write!(
                f,
                "`{}` has both a `{BAML_TOML}` and a `{BAML_WORKSPACE_TOML}`, but the top of a \
                 workspace is never a package. Move the package, with its `{BAML_TOML}`, into a \
                 folder in `{APPS_DIR}/` if you run or ship it, or in `{PACKAGES_DIR}/` if other \
                 packages use it.",
                top.display()
            ),
            ProblemKind::Misplaced {
                top,
                root,
                outer: Some(outer),
            } => write!(
                f,
                "`{place}/{BAML_TOML}` is inside the package `{}/`, and a package can't contain \
                 another one. Delete this `{BAML_TOML}`, or move `{place}/` directly into \
                 `{APPS_DIR}/` or `{PACKAGES_DIR}/` in `{}`.",
                from_top(top, outer),
                top.display(),
                place = from_top(top, root)
            ),
            ProblemKind::Misplaced {
                top,
                root,
                outer: None,
            } => write!(
                f,
                "`{}/` is a package in the wrong place: the packages of a workspace are directly \
                 inside `{APPS_DIR}/` or `{PACKAGES_DIR}/`. Move it to `{APPS_DIR}/{name}/` if you \
                 run or ship it, or to `{PACKAGES_DIR}/{name}/` if other packages use it, in `{}`.",
                from_top(top, root),
                top.display(),
                name = root.file_name().unwrap_or_default().to_string_lossy()
            ),
            ProblemKind::Linked { top, root, target } => write!(
                f,
                "`{}/` is a link to `{}`, and a package of a workspace has to be a folder of its \
                 own. Move the package here in place of the link. Or delete the link, and write \
                 `path = \"{1}\"` where other packages depend on it.",
                from_top(top, root),
                target.display()
            ),
            ProblemKind::NestedWorkspace { top, inner } => write!(
                f,
                "`{place}/` is a second workspace inside `{}`, and a workspace can't contain \
                 another one. Move its packages into `{APPS_DIR}/` or `{PACKAGES_DIR}/` at the top \
                 and delete `{place}/{BAML_WORKSPACE_TOML}`, or move `{place}/` out of this \
                 workspace.",
                top.display(),
                place = from_top(top, inner)
            ),
            ProblemKind::InNoPackage { top, files } => {
                let workspace = top.display();
                match files.as_slice() {
                    [file] => write!(
                        f,
                        "`{}` is in no package of the workspace `{workspace}`, so baml would \
                         never read it. ",
                        from_top(top, file)
                    )?,
                    _ => write!(
                        f,
                        "{} `.baml` files are in no package of the workspace `{workspace}`, so \
                         baml would never read them:\n{}\n",
                        files.len(),
                        listed(top, files)
                    )?,
                }
                write!(
                    f,
                    "Move {it} into a package in `{APPS_DIR}/` or `{PACKAGES_DIR}/`, or delete \
                     {it}. If baml isn't meant to read {it}, such as a test fixture, add {it} to a \
                     `.gitignore` or `.ignore` file.",
                    it = it(files)
                )
            }
            ProblemKind::SharedName { top, name, roots } => {
                let places: Vec<String> = roots
                    .iter()
                    .map(|root| format!("`{}/`", from_top(top, root)))
                    .collect();
                write!(
                    f,
                    "{} have the same name, `{name}`, but `-p {name}` has to mean one package. \
                     Change `name` in the `{BAML_TOML}` of all but one of them.",
                    places.join(" and ")
                )
            }
            ProblemKind::OutsideSources { top, root, files } => write!(
                f,
                "baml doesn't read {}, because a package's BAML files are in its \
                 `{BAML_SRC_DIR}/`. Move {} into `{}/`.",
                counted(top, files),
                it(files),
                from_top(top, &project_source_root(root))
            ),
            ProblemKind::Ignored { top, root, files } => {
                let sources = project_source_root(root);
                let place = match top {
                    Some(top) => from_top(top, &sources),
                    None => sources.display().to_string(),
                };
                write!(
                    f,
                    "baml doesn't read {} in `{place}`, because an ignore file such as \
                     `.gitignore` leaves {it} out. Change that file if baml should read {it}.",
                    counted(&sources, files),
                    it = it(files)
                )
            }
            ProblemKind::Dependency { key, fault } => describe_fault(f, &self.path, key, fault),
        }
    }
}

fn describe_fault(
    f: &mut fmt::Formatter<'_>,
    manifest: &Path,
    key: &str,
    fault: &Fault,
) -> fmt::Result {
    let example = format!("`{key} = {{ path = \"{PACKAGES_DIR}/{key}\" }}`");
    // The manifest with the entry.
    let path = manifest.display();
    match fault {
        Fault::Reserved => write!(f, "dependency name `{key}` in `{path}` is reserved"),
        Fault::NoManifest(missing) => write!(f, "dependency `{key}` can't be loaded: {missing}"),
        Fault::NotShared { used_in } => write!(
            f,
            "dependency `{key}` in `{}` has `workspace = true`, but `{path}` has no `{key}` in its \
             `[dependencies]`. Add it there, such as {example}.",
            used_in.display()
        ),
        Fault::NoSource => write!(
            f,
            "dependency `{key}` in `{path}` has to say where the package is, in one of these \
             ways: `{key} = {{ path = \"../{key}\" }}`, `{key} = {{ package = \
             \"organization/{key}\", version = \"^1.0\" }}`, both of those together, or `{key} = \
             {{ workspace = true }}`."
        ),
        Fault::Wanted(invalid) => write!(f, "dependency `{key}` in `{path}`: {invalid}."),
        Fault::NotLocked { wanted, lock } => write!(
            f,
            "dependency `{key}` in `{path}` is `{wanted}`, and `{}` has no version chosen for \
             it. Run `baml check` without `--locked` to choose one.",
            lock.display()
        ),
        Fault::Lock { lock, why } => write!(
            f,
            "dependency `{key}` in `{path}` is a package of the registry, and `{}` cannot be \
             read: {why}.",
            lock.display()
        ),
        Fault::NotDownloaded { id, folder } => write!(
            f,
            "dependency `{key}` in `{path}` is `{id}`, which is not downloaded: nothing is at \
             `{}`. Run `baml check` to download it.",
            folder.display()
        ),
        Fault::NoStore(wanted) => write!(
            f,
            "dependency `{key}` in `{path}` is `{wanted}`, and packages of a registry cannot \
             be used here yet."
        ),
        Fault::InNoWorkspace => write!(
            f,
            "dependency `{key}` in `{path}` has `workspace = true`, but the package is in no \
             workspace. Write the path: `{key} = {{ path = \"../{key}\" }}`."
        ),
        Fault::SharedWithoutPath => write!(
            f,
            "dependency `{key}` in `{path}` is the workspace's own entry, so it cannot say \
             `workspace = true`. Write where the package is, such as {example}."
        ),
        Fault::NotFound {
            written,
            resolved,
            instead,
        } => {
            write!(
                f,
                "dependency `{key}` in `{path}` has the path `{written}` (resolved to `{}`), which \
                 does not exist",
                resolved.display()
            )?;
            match instead {
                Some(instead) => write!(f, ". Did you mean `path = \"{instead}\"`?"),
                None => Ok(()),
            }
        }
        Fault::NotAFolder(found) => write!(
            f,
            "dependency `{key}` in `{path}` has the path `{}`, which is not a directory",
            found.display()
        ),
        Fault::NotAPackage { top, folder } => write!(
            f,
            "dependency `{key}` in `{path}` leads to `{}/`, which is not a package. The packages \
             that others can use are directly inside `{PACKAGES_DIR}/`. Create one there with \
             `baml new <NAME>`, move the BAML files into it, and change the `path`.",
            from_top(top, folder)
        ),
        Fault::App(found) => write!(
            f,
            "dependency `{key}` in `{path}` is an app (`{}`), and nothing can depend on an app. \
             Move the code they share into a package in `{PACKAGES_DIR}/` and depend on that.",
            found.display()
        ),
        Fault::Misplaced(problem) => {
            write!(
                f,
                "dependency `{key}` in `{path}` can't be loaded: {problem}"
            )
        }
    }
}

/// How many files a message names before it only counts the rest.
const NAMED_FILES: usize = 5;

fn it(files: &[PathBuf]) -> &'static str {
    if files.len() == 1 { "it" } else { "them" }
}

/// `path` as it reads from the top of the workspace.
fn from_top(top: &Path, path: &Path) -> String {
    path.strip_prefix(top)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// `files`, one to a line.
fn listed(top: &Path, files: &[PathBuf]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .take(NAMED_FILES)
        .map(|file| format!("  - {}", from_top(top, file)))
        .collect();
    if files.len() > NAMED_FILES {
        lines.push(format!("  - and {} more", files.len() - NAMED_FILES));
    }
    lines.join("\n")
}

/// `files` in a sentence: how many, and the first few.
fn counted(top: &Path, files: &[PathBuf]) -> String {
    let mut names: Vec<String> = files
        .iter()
        .take(NAMED_FILES)
        .map(|file| format!("`{}`", from_top(top, file)))
        .collect();
    if let [only] = names.as_slice() {
        return only.clone();
    }
    if files.len() > NAMED_FILES {
        names.push(format!("{} more", files.len() - NAMED_FILES));
    }
    format!("{} `.baml` files ({})", files.len(), names.join(", "))
}
