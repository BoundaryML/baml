//! Which package a command acts on, and reading that package into memory.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use baml_db::{
    BAML_SRC_DIR, BAML_TOML, Dependency, Name, ProjectDatabase, SourceRoot, SourceRootKind,
    SourceRootSpec, discover_baml_files,
    manifest::{self, BamlToml},
    project_search_dir, resolve_project_search_start,
    workspace::{self, NativeFiles, Package, Problems},
};

/// `--file` and `--project-dir` both name a source location.
pub(crate) fn validate_file_project_flags(
    file: Option<&Path>,
    project: Option<&Path>,
) -> Result<()> {
    if file.is_some() && project.is_some() {
        crate::usage_bail!(
            "`--file` and `--project-dir` are mutually exclusive; `--file` already names \
             the single source to load."
        );
    }
    Ok(())
}

pub(crate) fn resolve_standalone_file(file_path: &Path) -> Result<PathBuf> {
    let display = file_path.display().to_string();
    let canonical =
        std::fs::canonicalize(file_path).with_context(|| format!("file not found: {display}"))?;
    if !canonical.is_file() {
        anyhow::bail!("`{}` is not a file.", canonical.display());
    }
    if canonical.extension().and_then(|ext| ext.to_str()) != Some("baml") {
        anyhow::bail!(
            "`{}` is not a BAML source file. Use a `.baml` file with `--file`.",
            canonical.display()
        );
    }
    Ok(canonical)
}

/// Resolve a path suitable for project discovery. When `from` is omitted,
/// discovery starts at the current directory.
pub(crate) fn resolve_search_start(from: Option<&Path>) -> Result<PathBuf> {
    resolve_project_search_start(from).with_context(|| match from {
        Some(from) => format!("could not resolve path: {}", from.display()),
        None => "could not resolve current directory".to_string(),
    })
}

/// The packages of a workspace that a command acts on.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct PackagesArgs {
    /// Act on this package of the workspace, by its `name`. Repeatable.
    ///
    /// By default the command acts on the package you are in, or on every
    /// package from anywhere else in the workspace.
    #[arg(
        short = 'p',
        long = "package",
        value_name = "NAME",
        help_heading = "Package options"
    )]
    pub packages: Vec<String>,

    /// Act on every package of the workspace.
    #[arg(long, conflicts_with = "packages", help_heading = "Package options")]
    pub workspace: bool,
}

impl PackagesArgs {
    /// Whether the command line chose packages.
    pub(crate) fn is_explicit(&self) -> bool {
        self.workspace || !self.packages.is_empty()
    }
}

/// The package of a workspace that a command acts on.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct PackageArg {
    /// Act on this package of the workspace, by its `name`.
    ///
    /// By default the command acts on the package you are in, or on the only
    /// one there is.
    #[arg(
        short = 'p',
        long = "package",
        value_name = "NAME",
        help_heading = "Package options"
    )]
    pub package: Option<String>,
}

/// The packages a command can act on from where it runs.
#[derive(Debug)]
pub(crate) struct Scope {
    /// The top of the workspace; `None` for a package that is in none.
    pub(crate) workspace: Option<PathBuf>,
    pub(crate) packages: Vec<Package>,
    /// The package `from` is in. Anywhere else in a workspace is its top.
    here: Option<PathBuf>,
}

impl Scope {
    /// The packages around `from` (or cwd when omitted), or `None` when it is
    /// in no project. A project with anything to change is an error that says
    /// what.
    pub(crate) fn find(from: Option<&Path>) -> Result<Option<Self>> {
        let start = resolve_search_start(from)?;
        let location = workspace::locate(&NativeFiles, &start);
        let scope = match (&location.workspace, &location.package) {
            (Some(top), here) => Self::workspace(top.clone(), here.clone())?,
            (None, Some(root)) => Self {
                workspace: None,
                packages: vec![workspace::load_package(&NativeFiles, root)?],
                here: Some(root.clone()),
            },
            (None, None) => {
                refuse_missing_manifest(&start, from.is_some())?;
                return Ok(None);
            }
        };
        if from.is_some() {
            refuse_unread_files(&start, &location)?;
        }
        Ok(Some(scope))
    }

    fn workspace(top: PathBuf, here: Option<PathBuf>) -> Result<Self> {
        let loaded = workspace::load_workspace(&NativeFiles, &top);
        for warning in manifest::unknown_workspace_field_warnings(&loaded.manifest) {
            crate::reporter::print_warning(format_args!("{warning}"));
        }
        let mut problems = loaded.problems;
        // Finding packages skips ignored files; a command run in an ignored
        // package still has to hear that it is in the wrong place.
        if let Some(here) = &here
            && !loaded.packages.iter().any(|package| package.root == *here)
            && problems.is_empty()
        {
            problems.push(workspace::misplaced_package(&NativeFiles, &top, here));
        }
        if !problems.is_empty() {
            return Err(Problems(problems).into());
        }
        Ok(Self {
            workspace: Some(top),
            packages: loaded.packages,
            here,
        })
    }

    /// [`Self::find`], where being in no project is an error too.
    pub(crate) fn open(from: Option<&Path>) -> Result<Self> {
        if let Some(scope) = Self::find(from)? {
            return Ok(scope);
        }
        let start = resolve_search_start(from)?;
        refuse_missing_manifest(&start, true)?;
        anyhow::bail!(
            "`{}` doesn't look like it belongs to a BAML project: no `{BAML_TOML}` found in it or \
             its ancestors.\nRun `baml init` to start one here, or pass `--project-dir <DIR>` to \
             load the project there.",
            start.display()
        );
    }

    /// The package called `name`.
    fn take(&mut self, name: &str) -> Result<Package> {
        match self
            .packages
            .iter()
            .position(|package| package.name == name)
        {
            Some(index) => Ok(self.packages.remove(index)),
            None => crate::usage_bail!(
                "there is no package called `{name}` here. {}",
                self.available()
            ),
        }
    }

    fn available(&self) -> String {
        let names: Vec<_> = self
            .packages
            .iter()
            .map(|package| format!("`{}`", package.name))
            .collect();
        match names.as_slice() {
            [] => "The workspace has no packages yet.".to_string(),
            [only] => format!("The only one is {only}."),
            _ => format!("The packages are {}.", names.join(", ")),
        }
    }

    fn refuse_empty(&self) -> Result<()> {
        if let (Some(top), []) = (&self.workspace, self.packages.as_slice()) {
            anyhow::bail!(
                "the workspace `{}` has no packages yet. Create one with `baml new <NAME>`, or \
                 `baml new --app <NAME>` for something you run.",
                top.display()
            );
        }
        Ok(())
    }

    /// The one package a command acts on: the one called `name`, else the one
    /// `from` is in, else the only one. `command` is what the user typed.
    pub(crate) fn one(mut self, name: Option<&str>, command: &str) -> Result<Package> {
        self.refuse_empty()?;
        if let Some(name) = name {
            return self.take(name);
        }
        if let Some(here) = self.here.take()
            && let Some(index) = self
                .packages
                .iter()
                .position(|package| package.root == here)
        {
            return Ok(self.packages.remove(index));
        }
        if self.packages.len() == 1 {
            return Ok(self.packages.remove(0));
        }
        let how = if takes_package(command) {
            format!(
                "Pass `-p <NAME>`, such as `{command} -p {}`.",
                self.packages[0].name
            )
        } else {
            "Run it in that package's folder, or pass `--project-dir <DIR>`.".to_string()
        };
        crate::usage_bail!(
            "`{command}` acts on one package, and this workspace has several. {how} {}",
            self.available()
        );
    }

    /// The packages a command acts on: the chosen ones, else the one `from` is
    /// in, else all of them.
    pub(crate) fn many(mut self, chosen: &PackagesArgs) -> Result<Vec<Package>> {
        self.refuse_empty()?;
        if chosen.packages.is_empty() {
            if let Some(here) = self.here.take()
                && !chosen.workspace
            {
                self.packages.retain(|package| package.root == here);
            }
            return Ok(self.packages);
        }
        let mut names: Vec<&String> = Vec::new();
        for name in &chosen.packages {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.into_iter().map(|name| self.take(name)).collect()
    }
}

/// Whether `command` has `-p`.
fn takes_package(command: &str) -> bool {
    let root = crate::commands::RuntimeCli::command();
    command
        .split_whitespace()
        .skip(1)
        .try_fold(&root, |command, name| command.find_subcommand(name))
        .is_some_and(|command| {
            command
                .get_arguments()
                .any(|arg| arg.get_short() == Some('p'))
        })
}

/// Say which `baml.toml` to create when `start` is in no package but has BAML
/// files where one would be. `explicit` is whether the user meant this very
/// folder.
fn refuse_missing_manifest(start: &Path, explicit: bool) -> Result<()> {
    let folder = project_search_dir(start);
    let is_package = explicit && !baml_files_in(&folder).is_empty();
    match workspace::package_without_manifest(&NativeFiles, &folder, is_package) {
        Some(problem) => Err(Problems(vec![problem]).into()),
        None => Ok(()),
    }
}

/// The BAML files directly in `dir`, ignored ones too.
fn baml_files_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "baml"))
        .collect()
}

/// The user named `start`. Refuse to act on the project around it when that
/// doesn't read the BAML files there: they would be skipped without a word.
fn refuse_unread_files(start: &Path, location: &workspace::Location) -> Result<()> {
    let folder = project_search_dir(start);
    let packages = match (&location.package, &location.workspace) {
        (Some(root), _) => vec![root.clone()],
        (None, Some(top)) => workspace::package_folders(&NativeFiles, top),
        (None, None) => return Ok(()),
    };
    let source_roots: Vec<PathBuf> = packages
        .iter()
        .filter_map(|root| {
            let (_, src) = workspace::manifest_as_written(&NativeFiles, root)?;
            Some(workspace::source_root(root, &src))
        })
        .collect();
    // The folder of a package, or one above it, stands for the package.
    if source_roots
        .iter()
        .any(|source| source.starts_with(&folder))
    {
        return Ok(());
    }
    let mut files = discover_baml_files(&folder);
    if files.is_empty() {
        files = baml_files_in(&folder);
    }
    if files.is_empty() {
        return Ok(());
    }
    // Compared without links: a package may reach a folder through one.
    let real = |path: PathBuf| std::fs::canonicalize(&path).unwrap_or(path);
    let read: HashSet<PathBuf> = source_roots
        .iter()
        .flat_map(|source| discover_baml_files(source))
        .map(real)
        .collect();
    if files.into_iter().map(real).all(|file| read.contains(&file)) {
        return Ok(());
    }
    let folder_name = folder.display();
    match (&location.package, source_roots.as_slice()) {
        (Some(_), [source]) if !folder.starts_with(source) => {
            let own_package = match &location.workspace {
                Some(_) => format!(
                    "move the folder to `{}/` or `{}/` with a `{BAML_TOML}`",
                    workspace::APPS_DIR,
                    workspace::PACKAGES_DIR
                ),
                None => format!("create `{}`", folder.join(BAML_TOML).display()),
            };
            anyhow::bail!(
                "the `.baml` files in `{folder_name}` are in no package: the one around it only \
                 reads `{}`.\nMove them there, or {own_package} to make them a package of their \
                 own.",
                source.display()
            )
        }
        _ => anyhow::bail!(
            "baml would skip `.baml` files in `{folder_name}`: they are hidden, or a file such as \
             `.gitignore` leaves them out.\nMove them, or change that file."
        ),
    }
}

/// The folder of the package `from` (or cwd when omitted) is in, or of the only
/// package of its workspace. Reads no more than it has to, so it works for
/// commands that don't load the package's sources.
pub(crate) fn find_project_root_from(from: Option<&Path>) -> Result<Option<PathBuf>> {
    let start = resolve_search_start(from)?;
    let location = workspace::locate(&NativeFiles, &start);
    if from.is_some() {
        refuse_unread_files(&start, &location)?;
    }
    if location.package.is_some() {
        return Ok(location.package);
    }
    let Some(top) = location.workspace else {
        return Ok(None);
    };
    let mut packages = workspace::load_workspace(&NativeFiles, &top).packages;
    Ok((packages.len() == 1).then(|| packages.remove(0).root))
}

/// Whether `from` (or cwd when omitted) is in a package or a workspace. A
/// project that only lacks its `baml.toml` is an error; see
/// [`refuse_missing_manifest`] for `explicit`.
pub(crate) fn is_in_project(from: Option<&Path>, explicit: bool) -> Result<bool> {
    let start = resolve_search_start(from)?;
    let location = workspace::locate(&NativeFiles, &start);
    if location.package.is_none() && location.workspace.is_none() {
        refuse_missing_manifest(&start, explicit)?;
        return Ok(false);
    }
    Ok(true)
}

/// [`find_project_root_from`], where a workspace with several packages is an
/// error that asks for the one `command` should act on.
pub(crate) fn one_project_root(from: Option<&Path>, command: &str) -> Result<Option<PathBuf>> {
    let root = find_project_root_from(from)?;
    let start = resolve_search_start(from)?;
    if root.is_none() && workspace::locate(&NativeFiles, &start).workspace.is_some() {
        return Scope::open(from)?
            .one(None, command)
            .map(|package| Some(package.root));
    }
    Ok(root)
}

type DepEdge = (String, PathBuf);

/// One package reached through `[dependencies]`, with its sources read.
#[derive(Clone)]
pub(crate) struct ResolvedDependency {
    /// Canonical root directory of the dependency package.
    pub root: PathBuf,
    /// The folder its sources are in, relative to `root`.
    pub src: PathBuf,
    /// `[package].name`.
    pub package_name: String,
    /// Raw `baml.toml` content.
    pub manifest: String,
    /// Discovered `.baml` files in discovery order.
    pub files: Vec<(PathBuf, String)>,
    /// Direct dependency edges `(edge_name, canonical_dep_root)`.
    pub dep_edges: Vec<DepEdge>,
}

/// A package with every source read into memory but no [`ProjectDatabase`]
/// built yet.
///
/// [`build_db_from_sources`] reuses these already-read contents instead of
/// re-reading from disk.
#[derive(Clone)]
pub(crate) struct ResolvedProject {
    /// The folder holding `baml.toml`, or, outside any project, the folder the
    /// command looked from.
    pub root: PathBuf,
    /// The folder the sources are in, relative to `root`.
    pub src: PathBuf,
    /// `[package].name`; empty outside any project.
    pub name: String,
    /// The top of the workspace the package is in.
    pub workspace: Option<PathBuf>,
    /// `baml.toml` content; `None` outside any project.
    pub manifest: Option<String>,
    /// Discovered `.baml` files with contents, in discovery (sorted) order.
    pub files: Vec<(PathBuf, String)>,
    /// Everything reached through `[dependencies]`.
    pub dependencies: Vec<ResolvedDependency>,
    /// Direct dependency edges `(edge_name, canonical_dep_root)` on the root project.
    pub dep_edges: Vec<DepEdge>,
}

impl ResolvedProject {
    /// The folder the package's sources are in.
    pub(crate) fn source_root(&self) -> PathBuf {
        workspace::source_root(&self.root, &self.src)
    }

    /// What a command that looked from `root` and found no project acts on.
    pub(crate) fn projectless(root: PathBuf) -> Self {
        Self {
            root,
            src: PathBuf::new(),
            name: String::new(),
            workspace: None,
            manifest: None,
            files: Vec::new(),
            dependencies: Vec::new(),
            dep_edges: Vec::new(),
        }
    }
}

/// Every package `root_package` reaches through `[dependencies]`, each after
/// the ones it reaches itself, and the package's own edges. With `lenient`, an
/// unusable dependency is left out instead of being an error.
fn resolve_dependencies(
    root: &Path,
    manifest: &BamlToml,
    lenient: bool,
) -> Result<(Vec<ResolvedDependency>, Vec<DepEdge>)> {
    struct Walk {
        lenient: bool,
        /// Finished packages, in the order they were finished.
        done: Vec<ResolvedDependency>,
        /// The packages between the root and the one being read.
        stack: Vec<PathBuf>,
    }

    impl Walk {
        fn edges(&mut self, package: &Path, manifest: &BamlToml) -> Result<Vec<DepEdge>> {
            let mut edges = Vec::new();
            for (name, spec) in &manifest.dependencies {
                let target = workspace::dependency_root(&NativeFiles, package, name, spec)
                    .map_err(|problem| Problems(vec![problem]).into())
                    .and_then(|target| self.visit(name, target));
                match target {
                    Ok(target) => edges.push((name.clone(), target)),
                    Err(_) if self.lenient => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(edges)
        }

        fn visit(&mut self, name: &str, root: PathBuf) -> Result<PathBuf> {
            if self.stack.contains(&root) {
                anyhow::bail!(
                    "dependency cycle detected involving `{name}` (`{}`)",
                    root.display()
                );
            }
            if self.done.iter().any(|done| done.root == root) {
                return Ok(root);
            }
            let package = workspace::load_package(&NativeFiles, &root)
                .with_context(|| format!("dependency `{name}` can't be loaded"))?;
            self.stack.push(root.clone());
            let dep_edges = self.edges(&root, &package.manifest);
            self.stack.pop();
            let dep_edges = dep_edges?;
            self.done.push(ResolvedDependency {
                files: read_sources(&package.source_root())?,
                root: root.clone(),
                src: package.src,
                package_name: package.name,
                manifest: package.text,
                dep_edges,
            });
            Ok(root)
        }
    }

    let mut walk = Walk {
        lenient,
        done: Vec::new(),
        stack: vec![root.to_path_buf()],
    };
    let edges = walk.edges(root, manifest)?;
    Ok((walk.done, edges))
}

/// The `.baml` files below `source_root`, read across worker threads.
/// `collect` on an indexed parallel iterator preserves discovery order, so
/// `FileId` assignment (and with it diagnostic ordering) is the same as for a
/// serial read.
fn read_sources(source_root: &Path) -> Result<Vec<(PathBuf, String)>> {
    use rayon::prelude::*;
    discover_baml_files(source_root)
        .into_par_iter()
        .map(|path| {
            let content = std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            Ok((path, content))
        })
        .collect()
}

/// Read `package` and everything it depends on into memory.
pub(crate) fn resolve_package(package: Package) -> Result<ResolvedProject> {
    // Unknown keys are advisory, not fatal: a typo (`[scriptz]`,
    // `nmae = ...`) warns rather than silently no-ops, but a
    // forward-compatible manifest still loads.
    for warning in manifest::unknown_field_warnings(&package.manifest) {
        crate::reporter::print_warning(format_args!("{warning}"));
    }
    read_package(package, false)
}

fn read_package(package: Package, lenient: bool) -> Result<ResolvedProject> {
    let (dependencies, dep_edges) =
        resolve_dependencies(&package.root, &package.manifest, lenient)?;
    Ok(ResolvedProject {
        files: read_sources(&package.source_root())?,
        workspace: workspace::locate(&NativeFiles, &package.root).workspace,
        root: package.root,
        src: package.src,
        name: package.name,
        manifest: Some(package.text),
        dependencies,
        dep_edges,
    })
}

/// The package introspection (`describe`, `mir`, `run -e`) acts on, or `None`
/// in no project. A dependency that can't be loaded is left out, and a package
/// in no workspace may also have an unusable name or a broken manifest.
pub(crate) fn resolve_leniently(
    from: Option<&Path>,
    name: Option<&str>,
    command: &str,
) -> Result<Option<ResolvedProject>> {
    let location = workspace::locate(&NativeFiles, &resolve_search_start(from)?);
    let package = match (location.workspace, location.package, name) {
        (None, Some(root), None) => load_package_leniently(&root)?,
        _ => match Scope::find(from)? {
            Some(scope) => scope.one(name, command)?,
            None => return Ok(None),
        },
    };
    read_package(package, true).map(Some)
}

fn load_package_leniently(root: &Path) -> Result<Package> {
    let problems = match workspace::load_package(&NativeFiles, root) {
        Ok(package) => return Ok(package),
        Err(problems) => problems,
    };
    let toml_path = root.join(BAML_TOML);
    let text = std::fs::read_to_string(&toml_path)
        .with_context(|| format!("failed to read {}", toml_path.display()))?;
    let (manifest, src) = match manifest::parse(&text) {
        Ok(manifest) => {
            let src =
                workspace::source_folder(&NativeFiles, root, &manifest).map_err(|_| problems)?;
            (manifest, src)
        }
        // What `src` would be can't be read either.
        Err(_) => {
            let src = if root.join(BAML_SRC_DIR).is_dir() {
                PathBuf::from(BAML_SRC_DIR)
            } else {
                PathBuf::new()
            };
            (manifest::parse("").expect("an empty manifest parses"), src)
        }
    };
    Ok(Package {
        root: root.to_path_buf(),
        text,
        manifest,
        name: workspace::name_for_folder(root),
        src,
    })
}

/// A fresh [`ProjectDatabase`] holding the embedded stdlib and one empty
/// `Workspace` root at `root` (package [`RESERVED_USER_PACKAGE`]) — the one
/// database shape every CLI command compiles in. Returns the workspace root
/// handle so the caller can add files under it.
///
/// This is the constructor for databases that hold no package: standalone
/// `--file` compiles, `-e` expression probes, and the projectless
/// introspection fallback.
pub(crate) fn workspace_db(root: &Path) -> (ProjectDatabase, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let workspace = db
        .add_source_root(SourceRootSpec::new(root, SourceRootKind::Workspace))
        .unwrap_or_else(|err| unreachable!("a fresh database accepts one workspace root: {err}"));
    (db, workspace)
}

/// Build a [`ProjectDatabase`] from already-read sources, returning the
/// `Workspace` root they were added under.
pub(crate) fn build_db_from_sources(resolved: &ResolvedProject) -> (ProjectDatabase, SourceRoot) {
    let (db, roots) = build_db_from_packages(std::slice::from_ref(resolved));
    (db, roots[0])
}

/// One [`ProjectDatabase`] with a `Workspace` root for each of `packages`, in
/// that order, and a `Dependency` root for everything else they reach.
pub(crate) fn build_db_from_packages(
    packages: &[ResolvedProject],
) -> (ProjectDatabase, Vec<SourceRoot>) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let mut roots: BTreeMap<&Path, SourceRoot> = BTreeMap::new();

    let add = |db: &mut ProjectDatabase,
               spec: SourceRootSpec,
               manifest: Option<&str>,
               files: &[(PathBuf, String)]| {
        // A manifest that does not parse claims nothing: only introspection
        // gets this far with one.
        let claim = manifest
            .and_then(|content| manifest::parse(content).ok())
            .map(|manifest| manifest::claimed_identity(&manifest))
            .unwrap_or_default();
        let source_root = db
            .add_source_root(spec.claiming(claim))
            .unwrap_or_else(|err| unreachable!("each package is added once: {err}"));
        // Bulk registration: one root-file-list write instead of one per file
        // (the per-file path is O(files²) Vec copies + one salsa revision each).
        db.add_or_update_files_in(
            source_root,
            files
                .iter()
                .map(|(path, content)| (path.as_path(), content.as_str())),
        );
        source_root
    };

    let workspaces = packages
        .iter()
        .map(|package| {
            let root = add(
                &mut db,
                SourceRootSpec::new(&package.root, SourceRootKind::Workspace).reading(&package.src),
                package.manifest.as_deref(),
                &package.files,
            );
            roots.insert(&package.root, root);
            root
        })
        .collect();
    let mut dependencies: BTreeMap<&Path, &ResolvedDependency> = BTreeMap::new();
    for dependency in packages.iter().flat_map(|package| &package.dependencies) {
        if !packages
            .iter()
            .any(|package| package.root == dependency.root)
        {
            dependencies.insert(&dependency.root, dependency);
        }
    }
    for dependency in dependencies.values() {
        let root = add(
            &mut db,
            SourceRootSpec::new(&dependency.root, SourceRootKind::Dependency)
                .reading(&dependency.src)
                .named(Name::new(&dependency.package_name)),
            Some(&dependency.manifest),
            &dependency.files,
        );
        roots.insert(&dependency.root, root);
    }

    let edges = packages
        .iter()
        .map(|package| (&package.root, &package.dep_edges))
        .chain(
            dependencies
                .values()
                .map(|dependency| (&dependency.root, &dependency.dep_edges)),
        );
    for (from, edges) in edges {
        for (name, target) in edges {
            // Resolution has refused reserved names and cycles already, or left
            // them out.
            let _ = db.add_dependency(
                roots[from.as_path()],
                Dependency {
                    name: Name::new(name),
                    root: roots[target.as_path()],
                },
            );
        }
    }
    (db, workspaces)
}

/// The `--project-dir` that names the one package `command` acts on (see
/// [`Scope::one`]). `from` as it is when it already does, or when it is in no
/// project, which is for the loader to report.
pub(crate) fn one_project_dir(
    from: Option<&Path>,
    name: Option<&str>,
    command: &str,
) -> Result<Option<PathBuf>> {
    if name.is_none() {
        let location = workspace::locate(&NativeFiles, &resolve_search_start(from)?);
        if location.package.is_some() || location.workspace.is_none() {
            return Ok(from.map(Path::to_path_buf));
        }
    }
    Ok(Some(Scope::open(from)?.one(name, command)?.root))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::project_session::ProjectSession;

    const IN_BAML_SRC: &str = "[package]\nname = \"app\"\nsrc = \"baml_src\"\n";
    const MAIN: &str = "function main() -> int { 1 }";

    struct Project(tempfile::TempDir);

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            let project = Self(tempfile::tempdir().unwrap());
            for (path, text) in files {
                project.write(path, text);
            }
            project
        }

        /// `app`, `auth` and `search`, where `search` calls `auth` `identity`.
        fn workspace() -> Self {
            Self::new(&[
                ("baml.workspace.toml", ""),
                (
                    "apps/app/baml.toml",
                    &manifest("app", "auth = { path = \"../../packages/auth\" }"),
                ),
                ("apps/app/main.baml", MAIN),
                ("packages/auth/baml.toml", &manifest("auth", "")),
                (
                    "packages/auth/oauth/provider.baml",
                    "class Provider { name string }",
                ),
                (
                    "packages/search/baml.toml",
                    &manifest("search", "identity = { path = \"../auth\" }"),
                ),
                ("packages/search/index.baml", ""),
                ("docs/guide.md", ""),
            ])
        }

        fn root(&self) -> PathBuf {
            fs::canonicalize(self.0.path()).unwrap()
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn open(&self, from: &str) -> Result<ProjectSession> {
            ProjectSession::open(Some(&self.root().join(from)), None, "baml run")
        }

        fn open_lenient(&self, from: &str) -> Result<ProjectSession> {
            ProjectSession::open_lenient(Some(&self.root().join(from)), None, "baml describe")
        }

        /// What strict and lenient loading both say about `from`.
        fn error(&self, from: &str) -> String {
            let strict = self.open(from).err().expect("an error").to_string();
            let lenient = self.open_lenient(from).err().expect("an error");
            assert_eq!(strict, lenient.to_string());
            strict
        }

        /// The loaded files, from the top.
        fn files(&self, session: &ProjectSession) -> Vec<String> {
            let root = self.root();
            session
                .resolved
                .files
                .iter()
                .map(|(file, _)| {
                    let relative = file.strip_prefix(&root).unwrap();
                    relative.to_string_lossy().replace('\\', "/")
                })
                .collect()
        }

        fn many(&self, from: &str, names: &[&str], workspace: bool) -> Result<Vec<String>> {
            let packages = Scope::open(Some(&self.root().join(from)))?.many(&PackagesArgs {
                packages: names.iter().map(ToString::to_string).collect(),
                workspace,
            })?;
            Ok(packages.into_iter().map(|package| package.name).collect())
        }

        fn one(&self, from: &str, name: Option<&str>, command: &str) -> Result<String> {
            let scope = Scope::open(Some(&self.root().join(from)))?;
            Ok(scope.one(name, command)?.name)
        }
    }

    fn manifest(name: &str, dependencies: &str) -> String {
        format!("[package]\nname = \"{name}\"\n\n[dependencies]\n{dependencies}\n")
    }

    // ── One package ───────────────────────────────────────────────────────

    /// From any folder of the app, and only the folder `src` names is read.
    #[test]
    fn a_package_is_found_from_every_folder_in_it() {
        let project = Project::new(&[
            ("baml.toml", IN_BAML_SRC),
            ("baml_src/main.baml", MAIN),
            ("baml_src/llm/chat/reply.baml", ""),
            ("stray.baml", "function wrong() -> int { 2 }"),
            ("components/button.tsx", ""),
        ]);
        for from in ["", "baml_src", "baml_src/llm/chat", "components"] {
            for session in [project.open(from), project.open_lenient(from)] {
                let session = session.unwrap();
                assert_eq!(session.root(), &project.root());
                assert_eq!(
                    project.files(&session),
                    ["baml_src/llm/chat/reply.baml", "baml_src/main.baml"],
                    "{from}"
                );
            }
        }
    }

    #[test]
    fn a_flat_package_is_read_from_its_own_folder() {
        let project = Project::new(&[
            ("baml.toml", "[package]\nname = \"app\"\n"),
            ("main.baml", MAIN),
            ("llm/chat.baml", ""),
        ]);
        let session = project.open("llm").unwrap();
        assert_eq!(project.files(&session), ["llm/chat.baml", "main.baml"]);
    }

    /// A folder with BAML files and no `baml.toml` is not a project. The error
    /// has the whole file to create.
    #[test]
    fn a_baml_toml_is_required() {
        let project = Project::new(&[
            ("my-app/baml_src/main.baml", MAIN),
            ("my-app/web/index.ts", ""),
            ("flat/main.baml", MAIN),
        ]);
        for (from, root, written) in [
            (
                "my-app",
                "my-app",
                "name = \"my_app\"\n    src = \"baml_src\"",
            ),
            (
                "my-app/web",
                "my-app",
                "name = \"my_app\"\n    src = \"baml_src\"",
            ),
            ("flat", "flat", "name = \"flat\""),
        ] {
            let path = project.root().join(root).join(BAML_TOML);
            let error = project.error(from);
            assert!(
                error.contains(&format!("Create `{}`", path.display())),
                "{error}"
            );
            assert!(error.ends_with(written), "{error}");
        }
    }

    /// The name and `src` are fixed with one edit.
    #[test]
    fn a_manifest_that_has_to_change_gets_the_lines_to_write() {
        let project = Project::new(&[
            ("baml.toml", "[package]\nname = \"my-app\"\n"),
            ("baml_src/main.baml", MAIN),
        ]);
        let error = project.error("");
        assert!(
            error.ends_with("name = \"my_app\"\n    src = \"baml_src\""),
            "{error}"
        );
    }

    /// Introspection works with a name that can't be used and with a manifest
    /// that can't be read, since neither changes the sources.
    #[test]
    fn introspection_tolerates_a_broken_manifest() {
        for text in ["# no package table\n", "[package]\n", "[package\n"] {
            let project = Project::new(&[("baml.toml", text), ("main.baml", MAIN)]);
            assert!(project.open("").is_err(), "{text}");
            let session = project.open_lenient("").unwrap();
            assert_eq!(project.files(&session), ["main.baml"], "{text}");
        }
        let project = Project::new(&[("baml.toml", "[package\n"), ("baml_src/main.baml", MAIN)]);
        let session = project.open_lenient("").unwrap();
        assert_eq!(project.files(&session), ["baml_src/main.baml"]);
    }

    /// With no project there is still the standard library to look at.
    #[test]
    fn introspection_outside_a_project_has_the_standard_library() {
        let project = Project::new(&[]);
        let session = project.open_lenient("").unwrap();
        assert!(session.is_empty());
        let baml = baml_db::baml_compiler2_hir::package::lang_roots(&session.db)
            .get(baml_db::LangPackage::Baml)
            .unwrap();
        assert!(
            !baml_db::baml_compiler2_hir::package::package_items(&session.db, baml)
                .namespaces
                .is_empty()
        );
        let error = project.open("").err().unwrap().to_string();
        assert!(error.contains("baml init"), "{error}");
    }

    // ── Dependencies ──────────────────────────────────────────────────────

    /// A package inside another's source folder keeps its files.
    #[test]
    fn a_dependency_inside_the_source_folder_owns_its_files() {
        let project = Project::new(&[
            (
                "baml.toml",
                &format!(
                    "{IN_BAML_SRC}\n[dependencies]\nsub = {{ path = \"baml_src/deps/sub\" }}\n"
                ),
            ),
            (
                "baml_src/main.baml",
                "function main() -> int { sub.helper() }",
            ),
            ("baml_src/deps/sub/baml.toml", "[package]\nname = \"sub\"\n"),
            (
                "baml_src/deps/sub/lib.baml",
                "function helper() -> int { 42 }",
            ),
        ]);
        for session in [project.open(""), project.open_lenient("")] {
            let session = session.unwrap();
            assert_eq!(project.files(&session), ["baml_src/main.baml"]);
            let [dependency] = session.resolved.dependencies.as_slice() else {
                panic!("one dependency");
            };
            assert_eq!(dependency.files.len(), 1);
        }

        // With no files of its own, a package still has its dependency's.
        fs::remove_file(project.root().join("baml_src/main.baml")).unwrap();
        assert!(!project.open("").unwrap().is_empty());
        fs::remove_file(project.root().join("baml_src/deps/sub/lib.baml")).unwrap();
        assert!(project.open("").unwrap().is_empty());
    }

    #[test]
    fn a_dependency_needs_a_manifest_that_works() {
        let project = Project::new(&[
            (
                "app/baml.toml",
                &manifest("app", "identity = { path = \"../auth\" }"),
            ),
            ("auth/lib.baml", MAIN),
        ]);
        let error = |project: &Project| format!("{:#}", project.open("app").err().unwrap());
        let missing = error(&project);
        assert!(
            missing.starts_with("dependency `identity` can't be loaded: "),
            "{missing}"
        );
        assert!(missing.ends_with("name = \"auth\""), "{missing}");

        project.write("auth/baml.toml", "[package]\nname = \"my-auth\"\n");
        let unusable = error(&project);
        assert!(
            unusable.starts_with("dependency `identity` can't be loaded: "),
            "{unusable}"
        );
        assert!(unusable.ends_with("name = \"my_auth\""), "{unusable}");
    }

    #[test]
    fn introspection_leaves_out_unusable_dependencies() {
        let project = Project::new(&[
            (
                "app/baml.toml",
                &manifest(
                    "app",
                    "root = { path = \"../dep\" }\ngood = { path = \"../good\" }",
                ),
            ),
            ("app/main.baml", MAIN),
            ("dep/baml.toml", "[package]\nname = \"dep\"\n"),
            ("good/baml.toml", "[package]\nname = \"good\"\n"),
        ]);
        let error = project.open("app").err().unwrap().to_string();
        assert!(error.contains("reserved"), "{error}");
        let session = project.open_lenient("app").unwrap();
        let names: Vec<_> = session
            .resolved
            .dep_edges
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(names, ["good"]);
    }

    #[test]
    fn packages_can_not_depend_on_each_other_in_a_circle() {
        let project = Project::new(&[
            ("a/baml.toml", &manifest("a", "b = { path = \"../b\" }")),
            ("b/baml.toml", &manifest("b", "a = { path = \"../a\" }")),
        ]);
        let error = format!("{:#}", project.open("a").err().unwrap());
        assert!(error.contains("dependency cycle"), "{error}");
    }

    // ── Workspaces ────────────────────────────────────────────────────────

    #[test]
    fn commands_for_several_packages_act_on_the_one_here_or_on_all() {
        let project = Project::workspace();
        let all = ["app", "auth", "search"];
        for from in ["", "apps", "packages", "docs"] {
            assert_eq!(project.many(from, &[], false).unwrap(), all, "{from}");
        }
        for from in ["packages/auth", "packages/auth/oauth"] {
            assert_eq!(project.many(from, &[], false).unwrap(), ["auth"], "{from}");
            assert_eq!(project.many(from, &[], true).unwrap(), all, "{from}");
            assert_eq!(
                project
                    .many(from, &["search", "app", "search"], false)
                    .unwrap(),
                ["search", "app"],
                "{from}"
            );
        }
    }

    #[test]
    fn commands_for_one_package_ask_which() {
        let project = Project::workspace();
        for from in ["", "apps", "docs"] {
            let error = project.one(from, None, "baml run").unwrap_err().to_string();
            assert!(error.contains("`baml run -p app`"), "{error}");
            assert!(error.contains("`app`, `auth`, `search`"), "{error}");
            // A command without `-p` says what else to do.
            let error = project.one(from, None, "baml mir").unwrap_err().to_string();
            assert!(error.contains("--project-dir"), "{error}");
            assert_eq!(project.one(from, Some("auth"), "baml run").unwrap(), "auth");
        }
        let here = "packages/auth/oauth";
        assert_eq!(project.one(here, None, "baml run").unwrap(), "auth");
        assert_eq!(project.one(here, Some("app"), "baml run").unwrap(), "app");

        let error = project.one("", Some("nope"), "baml run").unwrap_err();
        assert!(error.to_string().contains("`nope`"), "{error}");
    }

    #[test]
    fn the_only_package_of_a_workspace_needs_no_name() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("apps/web/baml.toml", "[package]\nname = \"web\"\n"),
        ]);
        assert_eq!(project.one("", None, "baml run").unwrap(), "web");
        assert_eq!(
            find_project_root_from(Some(&project.root())).unwrap(),
            Some(project.root().join("apps/web"))
        );
    }

    #[test]
    fn an_empty_workspace_says_how_to_add_a_package() {
        let project = Project::new(&[("baml.workspace.toml", "")]);
        for error in [
            project.many("", &[], false).unwrap_err(),
            project.one("", None, "baml run").unwrap_err(),
        ] {
            assert!(error.to_string().contains("baml new"), "{error}");
        }
    }

    /// `-p` and `--workspace` also work in a project that is no workspace.
    #[test]
    fn a_single_package_can_be_named() {
        let project = Project::new(&[("baml.toml", "[package]\nname = \"app\"\n")]);
        assert_eq!(project.many("", &["app"], false).unwrap(), ["app"]);
        assert_eq!(project.many("", &[], true).unwrap(), ["app"]);
        assert_eq!(project.one("", Some("app"), "baml run").unwrap(), "app");
        assert!(project.many("", &["web"], false).is_err());
    }

    /// Whichever package a command is for, the layout has to be right.
    #[test]
    fn a_layout_error_stops_every_command() {
        let project = Project::workspace();
        project.write("main.baml", MAIN);
        let error = project.error("packages/auth");
        assert!(error.contains("`main.baml` is in no package"), "{error}");
        fs::remove_file(project.root().join("main.baml")).unwrap();

        project.write("tools/report/baml.toml", "[package]\nname = \"report\"\n");
        for from in ["tools/report", "packages/auth"] {
            let error = project.error(from);
            assert!(error.contains("`tools/report/`"), "{error}");
        }
    }

    /// A folder the user names has its BAML files read, or the command says why
    /// not. A folder without any stands for the package around it.
    #[test]
    fn the_files_of_a_named_folder_are_never_skipped() {
        let project = Project::new(&[
            ("baml.toml", "[package]\nname = \"app\"\nsrc = \"lib\"\n"),
            ("lib/main.baml", MAIN),
            ("lib/billing/fee.baml", ""),
            ("scratch/notes.md", ""),
        ]);
        let refused = |from: &str| {
            let from = project.root().join(from);
            let [scope, root] = [
                Scope::find(Some(&from)).map(drop).unwrap_err(),
                find_project_root_from(Some(&from)).map(drop).unwrap_err(),
            ]
            .map(|error| error.to_string());
            assert_eq!(scope, root);
            scope
        };
        for from in ["", "lib", "lib/billing", "scratch"] {
            assert_eq!(project.one(from, None, "baml run").unwrap(), "app");
        }

        project.write("scratch/other.baml", "");
        let error = refused("scratch");
        assert!(
            error.contains("`.baml` files in `")
                && error.contains(&format!(
                    "only reads `{}`",
                    project.root().join("lib").display()
                ))
                && error.contains(
                    &project
                        .root()
                        .join("scratch")
                        .join(BAML_TOML)
                        .display()
                        .to_string()
                ),
            "{error}"
        );
        // Naming the package itself is not naming that folder.
        assert_eq!(project.one("", None, "baml run").unwrap(), "app");

        project.write(".ignore", "ignored\n*.tmp.baml\n");
        project.write("lib/ignored/old.baml", "");
        project.write("lib/drafts/a.tmp.baml", "");
        for from in ["lib/ignored", "lib/drafts"] {
            let error = refused(from);
            assert!(error.contains("`.gitignore`"), "{error}");
        }
    }

    #[test]
    fn the_files_of_a_named_folder_in_a_workspace_are_never_skipped() {
        let project = Project::workspace();
        project.write("apps/app/baml.toml", IN_BAML_SRC);
        project.write("apps/app/baml_src/main.baml", MAIN);
        fs::remove_file(project.root().join("apps/app/main.baml")).unwrap();
        project.write("apps/app/scratch/other.baml", "");
        let error = project.error("apps/app/scratch");
        assert!(
            error.contains("only reads") && error.contains("move the folder to `apps/`"),
            "{error}"
        );

        project.write(".ignore", "ignored\n");
        project.write("ignored/old.baml", "");
        let error = project.error("ignored");
        assert!(error.contains("`.gitignore`"), "{error}");
        assert_eq!(project.many("docs", &[], false).unwrap().len(), 3);
    }

    /// Finding packages skips what git ignores; a command in an ignored
    /// package is still told that it is in the wrong place.
    #[test]
    fn an_ignored_package_is_misplaced_from_inside_it() {
        let project = Project::workspace();
        project.write(".ignore", "tools\n");
        project.write("tools/report/baml.toml", "[package]\nname = \"report\"\n");
        assert_eq!(
            project.one("packages/auth", None, "baml run").unwrap(),
            "auth"
        );
        let error = project.error("tools/report");
        assert!(error.contains("`tools/report/`"), "{error}");
    }

    /// Several packages share one database: each is there once, and a package
    /// that is selected itself is not loaded again as a dependency.
    #[test]
    fn selected_packages_share_one_database() {
        let project = Project::workspace();
        let packages: Vec<_> = Scope::open(Some(&project.root()))
            .unwrap()
            .many(&PackagesArgs::default())
            .unwrap()
            .into_iter()
            .map(|package| resolve_package(package).unwrap())
            .collect();
        let (db, roots) = build_db_from_packages(&packages);
        let kinds: Vec<_> = roots.iter().map(|root| root.kind(&db)).collect();
        assert_eq!(kinds, [SourceRootKind::Workspace; 3]);
        for (root, name) in [(roots[0], "auth"), (roots[2], "identity")] {
            let [dependency] = root
                .dependencies(&db)
                .iter()
                .filter(|dependency| dependency.name.as_str() == name)
                .collect::<Vec<_>>()[..]
            else {
                panic!("one dependency called {name}");
            };
            assert_eq!(dependency.root, roots[1]);
        }
    }
}
