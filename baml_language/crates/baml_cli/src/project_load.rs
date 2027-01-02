use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Deref,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use anyhow::{Context, Result};
use baml_db::{
    BAML_SRC_DIR, BAML_TOML, Dependency, Name, PackageClaim, ProjectDatabase, SourceRoot,
    SourceRootKind, SourceRootSpec, canonicalize_lossy, discover_baml_files, manifest,
    project_search_dir, project_source_root, resolve_project_search_start,
    workspace::{self, NativeFiles, Package, Packages, Problems},
};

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

pub(crate) fn resolve_search_start(from: Option<&Path>) -> Result<PathBuf> {
    resolve_project_search_start(from).with_context(|| match from {
        Some(from) => format!("could not resolve path: {}", from.display()),
        None => "could not resolve current directory".to_string(),
    })
}

fn locate(from: Option<&Path>) -> Result<(PathBuf, workspace::Location)> {
    let start = resolve_search_start(from)?;
    let mut location = workspace::locate(&NativeFiles, &start);
    if from.is_some() && location.workspace.is_none() {
        let folder = project_search_dir(&start);
        if location.package.is_none() || project_source_root(&folder).is_dir() {
            location.package = Some(folder);
        }
    }
    Ok((start, location))
}

pub(crate) fn not_in_a_project(from: Option<&Path>) -> Result<anyhow::Error> {
    Ok(anyhow::anyhow!(
        "`{}` doesn't look like it belongs to a BAML project — no `{BAML_TOML}` and no \
         `{BAML_SRC_DIR}/` directory found in it or its ancestors.\n\
         add a `{BAML_SRC_DIR}/` directory with your `.baml` files, run `baml init`, or pass \
         `--project-dir <DIR>` to load the project there.",
        resolve_search_start(from)?.display()
    ))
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

#[derive(Clone)]
pub(crate) struct Selected {
    root: PathBuf,
    workspace: Option<PathBuf>,
    packages: Rc<Packages<'static>>,
}

impl Deref for Selected {
    type Target = Package;

    fn deref(&self) -> &Package {
        self.packages.get(&self.root).expect("it has been read")
    }
}

impl Selected {
    pub(crate) fn alone(root: &Path) -> Self {
        let mut packages = Packages::new(&NativeFiles);
        packages.load(root);
        Self {
            root: root.to_path_buf(),
            workspace: None,
            packages: Rc::new(packages),
        }
    }

    fn sound(self) -> Result<Self> {
        if self.problems.is_empty() {
            return Ok(self);
        }
        Err(Problems(self.problems.clone()).into())
    }
}

pub(crate) struct Scope {
    pub(crate) workspace: Option<PathBuf>,
    pub(crate) packages: Vec<Selected>,
    here: Option<PathBuf>,
}

impl Scope {
    pub(crate) fn find(from: Option<&Path>) -> Result<Option<Self>> {
        Self::look(from, false)
    }

    fn look(from: Option<&Path>, lenient: bool) -> Result<Option<Self>> {
        let (start, location) = locate(from)?;
        let scope = match (&location.workspace, &location.package) {
            (Some(top), here) => Self::workspace(top.clone(), here.clone(), lenient)?,
            (None, Some(root)) => Self {
                workspace: None,
                packages: vec![Selected::alone(root).sound()?],
                here: Some(root.clone()),
            },
            (None, None) => return Ok(None),
        };
        if from.is_some() {
            refuse_unread_files(&start, &location)?;
        }
        Ok(Some(scope))
    }

    fn workspace(top: PathBuf, here: Option<PathBuf>, lenient: bool) -> Result<Self> {
        let mut packages = Packages::new(&NativeFiles);
        let loaded = packages.load_workspace(&top);
        for warning in packages.unknown_workspace_fields(&top) {
            crate::reporter::print_warning_once(warning);
        }
        for warning in &loaded.warnings {
            crate::reporter::print_warning_once(warning);
        }
        let mut problems = loaded.problems;
        if !lenient {
            problems.extend(loaded.dependency_problems);
        }
        // Finding packages skips ignored files; a command run in an ignored
        // package still has to hear that it is in the wrong place.
        if let Some(here) = &here
            && !loaded.members.contains(here)
            && problems.is_empty()
        {
            problems.push(workspace::misplaced_package(&NativeFiles, &top, here));
        }
        if !problems.is_empty() {
            return Err(Problems(problems).into());
        }
        let packages = Rc::new(packages);
        let select = |root| Selected {
            root,
            workspace: Some(top.clone()),
            packages: Rc::clone(&packages),
        };
        Ok(Self {
            packages: loaded.members.into_iter().map(select).collect(),
            workspace: Some(top.clone()),
            here,
        })
    }

    pub(crate) fn open(from: Option<&Path>) -> Result<Self> {
        if let Some(scope) = Self::find(from)? {
            return Ok(scope);
        }
        Err(not_in_a_project(from)?)
    }

    pub(crate) fn open_lenient(from: Option<&Path>) -> Result<Self> {
        let (start, location) = locate(from)?;
        if location.workspace.is_none()
            && let Some(root) = location.package.as_ref()
        {
            if from.is_some() {
                refuse_unread_files(&start, &location)?;
            }
            let package = Selected::alone(root);
            if !project_source_root(root).is_dir() {
                return Err(Problems(package.problems.clone()).into());
            }
            return Ok(Self {
                workspace: None,
                packages: vec![package],
                here: Some(root.clone()),
            });
        }
        if let Some(scope) = Self::look(from, true)? {
            return Ok(scope);
        }
        Err(not_in_a_project(from)?)
    }

    fn take(&mut self, name: &str) -> Result<Selected> {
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

    pub(crate) fn one(mut self, name: Option<&str>, command: &str) -> Result<Selected> {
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

    pub(crate) fn many(mut self, chosen: &PackagesArgs) -> Result<Vec<Selected>> {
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

fn named_baml_files(path: &Path) -> Vec<PathBuf> {
    let is_baml = |path: &PathBuf| path.extension().is_some_and(|ext| ext == "baml");
    if path.is_file() {
        return Some(path.to_path_buf())
            .filter(is_baml)
            .into_iter()
            .collect();
    }
    let mut files = discover_baml_files(path);
    files.extend(
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(is_baml),
    );
    files
}

fn refuse_unread_files(start: &Path, location: &workspace::Location) -> Result<()> {
    let folder = project_search_dir(start);
    let packages = match (&location.package, &location.workspace) {
        (Some(root), _) => vec![root.clone()],
        (None, Some(top)) => workspace::package_folders(&NativeFiles, top),
        (None, None) => return Ok(()),
    };
    let source_roots: Vec<PathBuf> = packages
        .iter()
        .map(|root| project_source_root(root))
        .filter(|source| source.is_dir())
        .collect();
    if source_roots.is_empty() && location.package.is_some() {
        return Ok(());
    }
    if !start.is_file()
        && source_roots
            .iter()
            .any(|source| source.starts_with(&folder))
    {
        return Ok(());
    }
    let files = named_baml_files(start);
    if files.is_empty() {
        return Ok(());
    }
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
                _ if project_source_root(&folder) == *source => String::new(),
                Some(_) => format!(
                    ", or into a package of their own in `{}/` or `{}/`, which `baml new <NAME>` \
                     creates",
                    workspace::APPS_DIR,
                    workspace::PACKAGES_DIR
                ),
                None => format!(
                    ", or into `{}/` to make `{folder_name}` a project of its own",
                    project_source_root(&folder).display()
                ),
            };
            anyhow::bail!(
                "the `.baml` files in `{folder_name}` are not in a project: the one around it only \
                 reads `{}/`.\nMove them there{own_package}.",
                source.display()
            )
        }
        _ => anyhow::bail!(
            "baml would skip `.baml` files in `{folder_name}`: they are hidden, or a file such as \
             `.gitignore` leaves them out.\nMove them, or change that file."
        ),
    }
}

pub(crate) fn find_project_root_from(from: Option<&Path>) -> Result<Option<PathBuf>> {
    let (start, location) = locate(from)?;
    if from.is_some() {
        refuse_unread_files(&start, &location)?;
    }
    if location.package.is_some() {
        return Ok(location.package);
    }
    let Some(top) = location.workspace else {
        return Ok(None);
    };
    let mut packages = workspace::package_folders(&NativeFiles, &top);
    Ok((packages.len() == 1).then(|| packages.remove(0)))
}

pub(crate) fn is_in_project(from: Option<&Path>) -> Result<bool> {
    let (_, location) = locate(from)?;
    Ok(location.package.is_some() || location.workspace.is_some())
}

pub(crate) fn baml_home(root: &Path) -> PathBuf {
    baml_db::project_resolution::find_baml_home(root).unwrap_or_else(|| root.to_path_buf())
}

pub(crate) fn one_project_root(from: Option<&Path>, command: &str) -> Result<Option<PathBuf>> {
    let (_, location) = locate(from)?;
    if location.package.is_some() || location.workspace.is_none() {
        return find_project_root_from(from);
    }
    let package = Scope::open(from)?.one(None, command)?;
    Ok(Some(package.root.clone()))
}

type DepEdge = (String, PathBuf);

#[derive(Clone)]
pub(crate) struct ResolvedPackage {
    pub root: PathBuf,
    pub name: String,
    pub claim: PackageClaim,
    pub files: Arc<[(PathBuf, String)]>,
    pub dep_edges: Vec<DepEdge>,
}

impl Default for ResolvedPackage {
    fn default() -> Self {
        Self {
            root: PathBuf::new(),
            name: String::new(),
            claim: PackageClaim::default(),
            files: Arc::from([]),
            dep_edges: Vec::new(),
        }
    }
}

type SourceCache = HashMap<PathBuf, Arc<[(PathBuf, String)]>>;

impl ResolvedPackage {
    fn read(
        package: &Package,
        dep_edges: Vec<DepEdge>,
        source_cache: &mut SourceCache,
    ) -> Result<Self> {
        let key = canonicalize_lossy(&package.root);
        let files = if let Some(cached) = source_cache.get(&key) {
            Arc::clone(cached)
        } else {
            let loaded: Arc<[(PathBuf, String)]> = read_sources(&package.root)?.into();
            source_cache.insert(key, Arc::clone(&loaded));
            loaded
        };
        Ok(Self {
            root: package.root.clone(),
            name: package.name.clone(),
            claim: manifest::package_claim(&package.manifest),
            files,
            dep_edges,
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct ResolvedProject {
    pub package: ResolvedPackage,
    pub workspace: Option<PathBuf>,
    pub dependencies: Vec<ResolvedPackage>,
}

impl ResolvedProject {
    pub(crate) fn projectless(root: PathBuf) -> Self {
        let package = ResolvedPackage {
            root,
            ..ResolvedPackage::default()
        };
        Self {
            package,
            ..Self::default()
        }
    }
}

struct Walk<'a, 'c> {
    packages: &'a Packages<'static>,
    lenient: bool,
    done: Vec<ResolvedPackage>,
    stack: Vec<(PathBuf, &'a str)>,
    source_cache: &'c mut SourceCache,
}

impl<'a> Walk<'a, '_> {
    fn edges(&mut self, package: &'a Package) -> Result<Vec<DepEdge>> {
        let mut edges = Vec::new();
        for dependency in &package.dependencies {
            let target = match &dependency.root {
                Ok(root) => self.visit(&dependency.key, root),
                Err(problem) => Err(Problems(vec![problem.clone()]).into()),
            };
            match target {
                Ok(target) => edges.push((dependency.key.clone(), target)),
                Err(_) if self.lenient => {}
                Err(error) => return Err(error),
            }
        }
        Ok(edges)
    }

    fn visit(&mut self, key: &str, root: &Path) -> Result<PathBuf> {
        if let Some(start) = self.stack.iter().position(|(above, _)| above == root) {
            let names: Vec<&str> = self.stack[start..]
                .iter()
                .chain([&self.stack[start]])
                .map(|(_, name)| *name)
                .collect();
            anyhow::bail!(
                "dependency cycle: `{}`. Packages can't depend on each other in a circle. \
                 Remove one of these dependencies, or move the code they share into a package \
                 of its own.",
                names.join(" -> ")
            );
        }
        if !self.done.iter().any(|done| done.root == root) {
            let package = self.packages.get(root).expect("dependencies are read too");
            if !package.problems.is_empty() {
                return Err(anyhow::Error::new(Problems(package.problems.clone()))
                    .context(format!("dependency `{key}` can't be loaded")));
            }
            self.stack.push((root.to_path_buf(), &package.name));
            let dep_edges = self.edges(package);
            self.stack.pop();
            self.done.push(ResolvedPackage::read(
                package,
                dep_edges?,
                self.source_cache,
            )?);
        }
        Ok(root.to_path_buf())
    }
}

/// The `.baml` files of the package at `root`, read across worker threads.
/// `collect` on an indexed parallel iterator preserves discovery order, so
/// `FileId` assignment (and with it diagnostic ordering) is the same as for a
/// serial read.
fn read_sources(root: &Path) -> Result<Vec<(PathBuf, String)>> {
    use rayon::prelude::*;
    discover_baml_files(&project_source_root(root))
        .into_par_iter()
        .map(|path| {
            let content = std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            Ok((path, content))
        })
        .collect()
}

pub(crate) fn resolve_package(package: &Selected) -> Result<ResolvedProject> {
    // Unknown keys are advisory, not fatal: a typo (`[scriptz]`,
    // `nmae = ...`) warns rather than silently no-ops, but a
    // forward-compatible manifest still loads.
    for warning in manifest::unknown_field_warnings(&package.manifest) {
        crate::reporter::print_warning_once(warning);
    }
    let resolved = read_package(package, false)?;
    for used in resolved.dependencies.iter().chain([&resolved.package]) {
        if let Some(warning) = workspace::ignored_sources(&NativeFiles, &used.root) {
            crate::reporter::print_warning_once(warning);
        }
    }
    Ok(resolved)
}

pub(crate) fn read_package(selected: &Selected, lenient: bool) -> Result<ResolvedProject> {
    let mut source_cache = SourceCache::new();
    read_package_with_cache(selected, lenient, &mut source_cache)
}

pub(crate) fn read_packages_lenient(selected: &[Selected]) -> Result<Vec<ResolvedProject>> {
    let mut source_cache = SourceCache::new();
    let mut resolved = Vec::with_capacity(selected.len());
    for pkg in selected {
        resolved.push(read_package_with_cache(pkg, true, &mut source_cache)?);
    }
    Ok(resolved)
}

fn read_package_with_cache(
    selected: &Selected,
    lenient: bool,
    source_cache: &mut SourceCache,
) -> Result<ResolvedProject> {
    let mut walk = Walk {
        packages: &selected.packages,
        lenient,
        done: Vec::new(),
        stack: vec![(canonicalize_lossy(&selected.root), &selected.name)],
        source_cache,
    };
    let dep_edges = walk.edges(selected)?;
    let mut packages = walk.done;
    packages.push(ResolvedPackage::read(selected, dep_edges, source_cache)?);
    let roots: Vec<PathBuf> = packages
        .iter()
        .map(|package| package.root.clone())
        .collect();
    for package in &mut packages {
        leave_to_inner_packages(&package.root, &mut package.files, &roots);
    }
    Ok(ResolvedProject {
        package: packages.pop().expect("the package itself is last"),
        workspace: selected.workspace.clone(),
        dependencies: packages,
    })
}

fn leave_to_inner_packages(root: &Path, files: &mut Arc<[(PathBuf, String)]>, roots: &[PathBuf]) {
    let source_root = project_source_root(root);
    let resolved = canonicalize_lossy(&source_root);
    let inner: Vec<PathBuf> = roots
        .iter()
        .filter_map(|other| {
            let other = canonicalize_lossy(other);
            Some(source_root.join(other.strip_prefix(&resolved).ok()?))
        })
        .collect();
    if inner.is_empty()
        || !files
            .iter()
            .any(|(path, _)| inner.iter().any(|root| path.starts_with(root)))
    {
        return;
    }
    *files = files
        .iter()
        .filter(|(path, _)| !inner.iter().any(|root| path.starts_with(root)))
        .cloned()
        .collect::<Vec<_>>()
        .into();
}

pub(crate) fn resolve_leniently(
    from: Option<&Path>,
    name: Option<&str>,
    command: &str,
) -> Result<Option<ResolvedProject>> {
    let (start, location) = locate(from)?;
    let package = match (&location.workspace, &location.package, name) {
        (None, Some(root), None) => {
            if from.is_some() {
                refuse_unread_files(&start, &location)?;
            }
            let package = Selected::alone(root);
            if !project_source_root(root).is_dir() {
                return Err(Problems(package.problems.clone()).into());
            }
            package
        }
        _ => match Scope::look(from, true)? {
            Some(scope) => scope.one(name, command)?,
            None if name.is_some() => return Err(not_in_a_project(from)?),
            None => return Ok(None),
        },
    };
    read_package(&package, true).map(Some)
}

pub(crate) fn workspace_db(root: &Path) -> (ProjectDatabase, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let workspace = db
        .add_source_root(SourceRootSpec::new(root, SourceRootKind::Workspace))
        .unwrap_or_else(|err| unreachable!("a fresh database accepts one workspace root: {err}"));
    (db, workspace)
}

pub(crate) fn build_db_from_sources(
    resolved: &ResolvedProject,
) -> Result<(ProjectDatabase, SourceRoot)> {
    let (db, roots) = build_db_from_packages(std::slice::from_ref(resolved))?;
    Ok((db, roots[0]))
}

pub(crate) fn build_db_from_packages(
    packages: &[ResolvedProject],
) -> Result<(ProjectDatabase, Vec<SourceRoot>)> {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let mut roots: BTreeMap<PathBuf, SourceRoot> = BTreeMap::new();

    let add = |db: &mut ProjectDatabase, spec: SourceRootSpec, package: &ResolvedPackage| {
        let source_root = db
            .add_source_root(spec.claiming(package.claim.clone()))
            .unwrap_or_else(|err| unreachable!("each package is added once: {err}"));
        // Bulk registration: one root-file-list write instead of one per file
        // (the per-file path is O(files²) Vec copies + one salsa revision each).
        db.add_or_update_files_in(
            source_root,
            package
                .files
                .iter()
                .map(|(path, content)| (path.as_path(), content.as_str())),
        )
        .with_context(|| format!("cannot load `{}`", package.root.display()))?;
        anyhow::Ok(source_root)
    };

    let workspaces = packages
        .iter()
        .map(|ResolvedProject { package, .. }| {
            let spec = SourceRootSpec::new(&package.root, SourceRootKind::Workspace);
            let root = add(&mut db, spec, package)?;
            roots.insert(canonicalize_lossy(&package.root), root);
            Ok(root)
        })
        .collect::<Result<_>>()?;
    let mut dependencies: BTreeMap<&Path, &ResolvedPackage> = BTreeMap::new();
    for dependency in packages.iter().flat_map(|package| &package.dependencies) {
        if !roots.contains_key(&canonicalize_lossy(&dependency.root)) {
            dependencies.insert(&dependency.root, dependency);
        }
    }
    for dependency in dependencies.values() {
        let spec = SourceRootSpec::new(&dependency.root, SourceRootKind::Dependency)
            .named(Name::new(&dependency.name));
        let root = add(&mut db, spec, dependency)?;
        roots.insert(canonicalize_lossy(&dependency.root), root);
    }

    let used = packages
        .iter()
        .map(|project| &project.package)
        .chain(dependencies.into_values());
    for package in used {
        let from = canonicalize_lossy(&package.root);
        for (name, target) in &package.dep_edges {
            // Lenient workspace loading resolves each member independently, so
            // a dependency cycle between two members can leave each member with
            // its own outgoing edge. Preserve `ProjectDatabase`'s acyclic
            // invariant without silently hiding which alias was omitted.
            if let Err(err) = db.add_dependency(
                roots[&from],
                Dependency {
                    name: Name::new(name),
                    root: roots[&canonicalize_lossy(target)],
                },
            ) {
                crate::reporter::print_warning_once(format!(
                    "omitting dependency `{name}` of package `{}`: {err}",
                    package.name
                ));
            }
        }
    }
    crate::macros::expand(&mut db);
    Ok((db, workspaces))
}

pub(crate) fn one_project_dir(
    from: Option<&Path>,
    name: Option<&str>,
    command: &str,
) -> Result<Option<PathBuf>> {
    if name.is_none() {
        let (_, location) = locate(from)?;
        if location.package.is_some() || location.workspace.is_none() {
            return Ok(from.map(Path::to_path_buf));
        }
    }
    Ok(Some(Scope::open(from)?.one(name, command)?.root.clone()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;
    use crate::project_session::ProjectSession;

    struct LoadedProject {
        session: ProjectSession,
        files: Vec<PathBuf>,
    }

    impl LoadedProject {
        fn new(session: ProjectSession) -> Self {
            let files = session.resolved.package.files.iter();
            Self {
                files: files.map(|(path, _)| path.clone()).collect(),
                session,
            }
        }

        fn root(&self) -> &Path {
            &self.session.resolved.package.root
        }
    }

    fn load_project_from(from: Option<&Path>) -> Result<LoadedProject> {
        ProjectSession::open(from, None, "baml run").map(LoadedProject::new)
    }

    fn load_project_or_default(from: Option<&Path>) -> Result<LoadedProject> {
        ProjectSession::open_lenient(from, None, "baml describe").map(LoadedProject::new)
    }

    fn resolve_project_sources(from: Option<&Path>) -> Result<ResolvedProject> {
        load_project_from(from).map(|loaded| loaded.session.resolved)
    }

    fn resolve_project_name(from: Option<&Path>) -> Result<String> {
        resolve_project_sources(from).map(|project| project.package.name)
    }

    fn relative_files(files: &[PathBuf], root: &Path) -> Vec<String> {
        files
            .iter()
            .map(|file| {
                let relative = file.strip_prefix(root).unwrap();
                relative.to_string_lossy().replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn a_project_without_baml_src_is_an_error() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let nested = root.join("oauth");
        fs::create_dir(&nested).unwrap();
        fs::write(root.join("main.baml"), "function main() -> int { 1 }").unwrap();

        let expected = |root: &Path| {
            format!(
                "`{0}` has no `baml_src/` folder, which a project's BAML files have to be in.\n\
                 Create `{1}/` and move the `.baml` files into it.",
                root.display(),
                root.join("baml_src").display()
            )
        };
        let assert_missing = |from: &Path, root: &Path| {
            let strict = load_project_from(Some(from)).err().unwrap();
            assert_eq!(strict.to_string(), expected(root));
            let lenient = load_project_or_default(Some(from)).err().unwrap();
            assert_eq!(lenient.to_string(), expected(root));
        };
        assert_missing(&root, &root);

        fs::write(root.join(BAML_TOML), valid_manifest()).unwrap();
        assert_missing(&root, &root);
        assert_missing(&nested, &root);
    }

    #[test]
    fn a_dependency_without_baml_src_is_an_error_that_names_it() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir_all(root.join("app/baml_src")).unwrap();
        fs::create_dir(root.join("auth")).unwrap();
        fs::write(root.join("auth/lib.baml"), "function f() -> int { 1 }").unwrap();
        fs::write(
            root.join("app/baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\nidentity = { path = \"../auth\" }\n",
        )
        .unwrap();

        let error = resolve_project_sources(Some(&root.join("app")))
            .err()
            .expect("the dependency has no baml_src/");
        let message = format!("{error:#}");
        assert!(
            message.starts_with("dependency `identity` can't be loaded: "),
            "{message}"
        );
        assert!(
            message.contains(&format!(
                "Create `{}/`",
                root.join("auth/baml_src").display()
            )),
            "{message}"
        );
    }

    #[test]
    fn an_explicit_folder_next_to_baml_src_never_skips_its_files() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let scratch = root.join("scratch");
        fs::create_dir(root.join("baml_src")).unwrap();
        fs::create_dir(&scratch).unwrap();
        fs::write(root.join("baml_src/main.baml"), "").unwrap();

        for manifest in [false, true] {
            if manifest {
                fs::write(root.join(BAML_TOML), valid_manifest()).unwrap();
            }
            let loaded = load_project_from(Some(&scratch)).unwrap();
            assert_eq!(loaded.root(), root);
            assert_eq!(relative_files(&loaded.files, &root), ["baml_src/main.baml"]);

            fs::write(scratch.join("other.baml"), "").unwrap();
            let expected = format!(
                "the `.baml` files in `{0}` are not in a project: the one around it only reads \
                 `{1}/`.\nMove them there, or into `{2}/` to make `{0}` a project of its own.",
                scratch.display(),
                root.join("baml_src").display(),
                scratch.join("baml_src").display()
            );
            let strict = load_project_from(Some(&scratch)).err().unwrap();
            assert_eq!(strict.to_string(), expected);
            let lenient = load_project_or_default(Some(&scratch)).err().unwrap();
            assert_eq!(lenient.to_string(), expected);
            fs::remove_file(scratch.join("other.baml")).unwrap();
        }
    }

    #[test]
    fn an_explicit_folder_with_baml_src_is_its_own_project() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let child = root.join("child");
        fs::create_dir_all(child.join("baml_src/oauth")).unwrap();
        fs::create_dir(root.join("baml_src")).unwrap();
        fs::write(root.join(BAML_TOML), valid_manifest()).unwrap();
        fs::write(root.join("baml_src/main.baml"), "").unwrap();
        fs::write(child.join("baml_src/oauth/lib.baml"), "").unwrap();

        let resolved = resolve_project_sources(Some(&child)).unwrap();
        assert_eq!(resolved.package.root, child);
        assert_eq!(resolved.package.claim, PackageClaim::default());
        assert_eq!(resolved.package.files.len(), 1);
        assert_eq!(
            resolved.package.files[0].0,
            child.join("baml_src/oauth/lib.baml")
        );
    }

    #[test]
    fn a_package_inside_baml_src_keeps_its_files() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let inner = root.join("baml_src/inner");
        fs::create_dir_all(inner.join("baml_src")).unwrap();
        for dir in [&root, &inner] {
            fs::write(dir.join(BAML_TOML), valid_manifest()).unwrap();
            fs::write(dir.join("baml_src/main.baml"), "").unwrap();
        }

        let outer = load_project_from(Some(&root)).unwrap();
        assert_eq!(relative_files(&outer.files, &root), ["baml_src/main.baml"]);
        let loaded = load_project_from(Some(&inner.join("baml_src"))).unwrap();
        assert_eq!(loaded.root(), inner);
        assert_eq!(
            relative_files(&loaded.files, &inner),
            ["baml_src/main.baml"]
        );
    }

    #[test]
    fn accepts_baml_src_only_without_baml_toml() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();

        let loaded = load_project_from(Some(tmp.path())).unwrap();
        let files = &loaded.files;
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn baml_src_only_ignores_loose_root_files() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();
        fs::write(
            tmp.path().join("stray.baml"),
            "function wrong() -> int { 2 }",
        )
        .unwrap();

        let loaded = load_project_from(Some(tmp.path())).unwrap();
        let files = &loaded.files;
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn rejects_baml_toml_without_package_table() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), "# empty\n").unwrap();
        let err = load_project_from(Some(tmp.path())).err().unwrap();
        let msg = format!("{err}");
        assert!(msg.contains("[package]"), "got: {msg}");
    }

    #[test]
    fn rejects_baml_toml_with_package_but_no_name() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), "[package]\n").unwrap();
        let err = load_project_from(Some(tmp.path())).err().unwrap();
        let msg = format!("{err}");
        assert!(msg.contains("name"), "got: {msg}");
    }

    #[test]
    fn rejects_baml_toml_with_empty_name() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), "[package]\nname = \"\"\n").unwrap();
        let err = load_project_from(Some(tmp.path())).err().unwrap();
        assert!(format!("{err}").contains("cannot be empty"));
    }

    #[test]
    fn resolve_project_name_uses_package_name() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"my_app\"\n",
        )
        .unwrap();
        fs::create_dir(tmp.path().join("baml_src")).unwrap();
        assert_eq!(resolve_project_name(Some(tmp.path())).unwrap(), "my_app");
    }

    #[test]
    fn resolve_project_name_falls_back_to_dir_name() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("my-cool-project");
        fs::create_dir(&proj).unwrap();
        fs::create_dir(proj.join("baml_src")).unwrap();

        assert_eq!(
            resolve_project_name(Some(&proj)).unwrap(),
            "my-cool-project"
        );
    }

    fn valid_manifest() -> &'static str {
        "[package]\nname = \"test_project\"\n"
    }

    #[test]
    fn accepts_dir_with_baml_toml() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        fs::create_dir(tmp.path().join("baml_src")).unwrap();
        fs::write(
            tmp.path().join("baml_src/a.baml"),
            "function main() -> int { 1 }",
        )
        .unwrap();

        let loaded = load_project_from(Some(tmp.path())).unwrap();
        let files = &loaded.files;
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("a.baml"));
    }

    #[test]
    fn project_loader_walks_up_from_baml_src_dir() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();

        let loaded = load_project_from(Some(&src)).unwrap();
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn project_loader_walks_up_from_nested_baml_src_dir() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let nested = tmp.path().join("baml_src/nested/deeper");
        fs::create_dir_all(&nested).unwrap();
        fs::write(
            tmp.path().join("baml_src/main.baml"),
            "function main() -> int { 1 }",
        )
        .unwrap();

        let loaded = load_project_from(Some(&nested)).unwrap();
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn project_loader_prefers_baml_toml_over_nearer_baml_src_marker() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let nested = tmp.path().join("child/baml_src/nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(
            tmp.path().join("child/baml_src/child.baml"),
            "function child() -> int { 1 }",
        )
        .unwrap();
        fs::create_dir(tmp.path().join("baml_src")).unwrap();
        fs::write(
            tmp.path().join("baml_src/main.baml"),
            "function main() -> int { 1 }",
        )
        .unwrap();

        let loaded = load_project_from(Some(&nested)).unwrap();
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn introspection_loads_explicit_project_and_stdlib() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("baml_src")).unwrap();
        fs::write(
            tmp.path().join("baml_src/a.baml"),
            "function main() -> int { 1 }",
        )
        .unwrap();

        let loaded = load_project_or_default(Some(tmp.path())).unwrap();
        let db = &loaded.session.db;
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("a.baml"));
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        let baml_pkg = baml_db::baml_compiler2_hir::package::lang_roots(db)
            .get(baml_db::LangPackage::Baml)
            .unwrap();
        assert!(
            !baml_db::baml_compiler2_hir::package::package_items(db, baml_pkg)
                .namespaces
                .is_empty(),
            "stdlib `baml` package missing from default state"
        );
    }

    #[test]
    fn introspection_loads_baml_src_only_project() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();

        let loaded = load_project_or_default(Some(tmp.path())).unwrap();
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn walk_up_finds_ancestor_project() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();
        let nested = src.join("nested");
        fs::create_dir(&nested).unwrap();

        let loaded = load_project_or_default(Some(&nested)).unwrap();
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn walk_up_finds_ancestor_baml_src_only_project() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();
        let nested = src.join("nested");
        fs::create_dir(&nested).unwrap();

        let loaded = load_project_or_default(Some(&nested)).unwrap();
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn walk_up_tolerates_invalid_manifest() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), "# no package table\n").unwrap();
        fs::create_dir(tmp.path().join("baml_src")).unwrap();
        fs::write(
            tmp.path().join("baml_src/a.baml"),
            "function main() -> int { 1 }",
        )
        .unwrap();

        assert!(load_project_from(Some(tmp.path())).is_err());
        let loaded = load_project_or_default(Some(tmp.path())).unwrap();
        let files = &loaded.files;
        assert_eq!(files.len(), 1, "got files: {files:?}");
    }

    #[test]
    fn baml_src_layout_walks_only_baml_src_subtree() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();
        fs::write(
            tmp.path().join("stray.baml"),
            "function wrong() -> int { 2 }",
        )
        .unwrap();

        let loaded = load_project_from(Some(tmp.path())).unwrap();
        let files = &loaded.files;
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    #[test]
    fn project_does_not_steal_nested_dependency_files() {
        let tmp = TempDir::new().unwrap();
        let dep_dir = tmp.path().join("baml_src/deps/sub");
        fs::create_dir_all(dep_dir.join("baml_src")).unwrap();
        fs::write(dep_dir.join("baml.toml"), "[package]\nname = \"sub\"\n").unwrap();
        fs::write(
            dep_dir.join("baml_src/lib.baml"),
            "function helper() -> int { 42 }",
        )
        .unwrap();

        fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\nsub = { path = \"baml_src/deps/sub\" }\n",
        )
        .unwrap();
        fs::write(
            tmp.path().join("baml_src/main.baml"),
            "function main() -> int { sub.helper() }",
        )
        .unwrap();

        let strict = resolve_project_sources(Some(tmp.path())).unwrap();
        assert_eq!(
            strict.package.files.len(),
            1,
            "root files: {:?}",
            strict.package.files
        );
        assert!(strict.package.files[0].0.ends_with("main.baml"));
        assert_eq!(strict.dependencies.len(), 1);
        assert_eq!(strict.dependencies[0].files.len(), 1);
        assert!(strict.dependencies[0].files[0].0.ends_with("lib.baml"));

        let lenient = load_project_or_default(Some(tmp.path()))
            .unwrap()
            .session
            .resolved;
        assert_eq!(
            lenient.package.files.len(),
            1,
            "lenient root files: {:?}",
            lenient.package.files
        );
        assert!(lenient.package.files[0].0.ends_with("main.baml"));

        fs::remove_file(dep_dir.join("baml.toml")).unwrap();
        let manifest_less = resolve_project_sources(Some(tmp.path())).unwrap();
        assert_eq!(manifest_less.package.files.len(), 1);
        assert_eq!(manifest_less.dependencies[0].files.len(), 1);

        fs::remove_file(tmp.path().join("baml_src/main.baml")).unwrap();
        let dep_only_session = ProjectSession::open(Some(tmp.path()), None, "baml run").unwrap();
        assert!(dep_only_session.resolved.package.files.is_empty());
        assert!(!dep_only_session.is_empty());

        fs::remove_file(dep_dir.join("baml_src/lib.baml")).unwrap();
        let empty_session = ProjectSession::open(Some(tmp.path()), None, "baml run").unwrap();
        assert!(empty_session.is_empty());
    }

    #[test]
    fn reserved_dependency_name_errors_in_strict_and_skips_in_lenient() {
        let tmp = TempDir::new().unwrap();
        let app_dir = tmp.path().join("app");
        let dep_dir = tmp.path().join("dep");
        let good_dir = tmp.path().join("good");
        fs::create_dir_all(app_dir.join("baml_src")).unwrap();
        fs::create_dir_all(dep_dir.join("baml_src")).unwrap();
        fs::create_dir_all(good_dir.join("baml_src")).unwrap();
        fs::write(dep_dir.join("baml.toml"), "[package]\nname = \"dep\"\n").unwrap();
        fs::write(
            dep_dir.join("baml_src/dep.baml"),
            "function d() -> int { 1 }",
        )
        .unwrap();
        fs::write(good_dir.join("baml.toml"), "[package]\nname = \"good\"\n").unwrap();
        fs::write(
            good_dir.join("baml_src/good.baml"),
            "function g() -> int { 2 }",
        )
        .unwrap();
        fs::write(
            app_dir.join("baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\nroot = { path = \"../dep\" }\ngood = { path = \"../good\" }\n",
        )
        .unwrap();
        fs::write(
            app_dir.join("baml_src/main.baml"),
            "function main() -> int { 0 }",
        )
        .unwrap();

        let err = resolve_project_sources(Some(&app_dir))
            .err()
            .expect("expected reserved dependency error");
        assert!(
            format!("{err}").contains("reserved"),
            "expected reserved dependency error, got: {err}"
        );

        let loaded = load_project_or_default(Some(&app_dir)).unwrap();
        assert_eq!(loaded.files.len(), 1);
    }
}

#[cfg(test)]
mod workspace_tests {
    use std::fs;

    use super::*;
    use crate::project_session::ProjectSession;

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

        fn workspace() -> Self {
            Self::new(&[
                ("baml.workspace.toml", ""),
                (
                    "apps/app/baml.toml",
                    &manifest("app", "auth = { path = \"../../packages/auth\" }"),
                ),
                ("apps/app/baml_src/main.baml", MAIN),
                ("packages/auth/baml.toml", &manifest("auth", "")),
                (
                    "packages/auth/baml_src/oauth/provider.baml",
                    "class Provider { name: string }",
                ),
                (
                    "packages/search/baml.toml",
                    &manifest("search", "identity = { path = \"../auth\" }"),
                ),
                ("packages/search/baml_src/index.baml", ""),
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

        fn error(&self, from: &str) -> String {
            let strict = self.open(from).err().expect("an error").to_string();
            let lenient = self.open_lenient(from).err().expect("an error");
            assert_eq!(strict, lenient.to_string());
            strict
        }

        fn many(&self, from: &str, names: &[&str], workspace: bool) -> Result<Vec<String>> {
            let packages = Scope::open(Some(&self.root().join(from)))?.many(&PackagesArgs {
                packages: names.iter().map(ToString::to_string).collect(),
                workspace,
            })?;
            Ok(packages
                .iter()
                .map(|package| package.name.clone())
                .collect())
        }

        fn one(&self, from: &str, name: Option<&str>, command: &str) -> Result<String> {
            let scope = Scope::open(Some(&self.root().join(from)))?;
            Ok(scope.one(name, command)?.name.clone())
        }
    }

    fn manifest(name: &str, dependencies: &str) -> String {
        format!("[package]\nname = \"{name}\"\n\n[dependencies]\n{dependencies}\n")
    }

    #[test]
    fn the_manifest_of_a_dependency_is_optional_but_has_to_work() {
        let project = Project::new(&[
            (
                "app/baml.toml",
                &manifest("app", "identity = { path = \"../auth\" }"),
            ),
            ("auth/baml_src/lib.baml", MAIN),
            ("app/baml_src/main.baml", MAIN),
        ]);
        let error = |project: &Project| format!("{:#}", project.open("app").err().unwrap());
        assert_eq!(
            project.open("app").unwrap().resolved.dependencies[0].name,
            "auth"
        );

        project.write("auth/baml.toml", "[package]\nname = \"my-auth\"\n");
        let unusable = error(&project);
        assert!(
            unusable.starts_with("dependency `identity` can't be loaded: "),
            "{unusable}"
        );
        assert!(unusable.ends_with("name = \"my_auth\""), "{unusable}");
    }

    #[cfg(unix)]
    #[test]
    fn a_package_is_the_same_however_its_path_is_spelled() {
        let project = Project::workspace();
        let links = tempfile::tempdir().unwrap();
        let top = links.path().join("top");
        std::os::unix::fs::symlink(project.root(), &top).unwrap();
        let load = |folder: &str| {
            let package = Selected::alone(&top.join(folder)).sound().unwrap();
            resolve_package(&package)
        };
        let packages = [
            load("apps/app").unwrap(),
            load("packages/auth").unwrap(),
            load("packages/search").unwrap(),
        ];
        let (db, roots) = build_db_from_packages(&packages).unwrap();
        assert_eq!(roots.len(), 3);
        for user in [roots[0], roots[2]] {
            let uses = user.dependencies(&db);
            assert!(uses.iter().any(|dependency| dependency.root == roots[1]));
        }

        project.write(
            "old/baml.toml",
            &manifest("old", "x = { path = \"baml_src/x\" }"),
        );
        project.write("old/baml_src/x/baml_src/a.baml", "");
        std::fs::remove_file(project.root().join("baml.workspace.toml")).unwrap();
        let old = load("old").unwrap();
        assert!(old.package.files.is_empty(), "{:?}", old.package.files);
        assert_eq!(old.dependencies[0].files.len(), 1);
        project.write("baml.workspace.toml", "");

        project.write(
            "packages/auth/baml.toml",
            &manifest("auth", "search = { path = \"../search\" }"),
        );
        let error = format!("{:#}", load("packages/auth").err().unwrap());
        assert!(error.contains("`auth -> search -> auth`"), "{error}");
    }

    #[test]
    fn packages_can_not_depend_on_each_other_in_a_circle() {
        let project = Project::new(&[
            ("a/baml.toml", &manifest("a", "b = { path = \"../b\" }")),
            ("b/baml.toml", &manifest("b", "a = { path = \"../a\" }")),
            ("a/baml_src/a.baml", ""),
            ("b/baml_src/b.baml", ""),
        ]);
        let error = format!("{:#}", project.open("a").err().unwrap());
        assert!(error.contains("dependency cycle: `a -> b -> a`"), "{error}");
    }

    #[test]
    fn commands_for_several_packages_act_on_the_one_here_or_on_all() {
        let project = Project::workspace();
        let all = ["app", "auth", "search"];
        for from in ["", "apps", "packages", "docs"] {
            assert_eq!(project.many(from, &[], false).unwrap(), all, "{from}");
        }
        for from in ["packages/auth", "packages/auth/baml_src/oauth"] {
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
            let error = project.one(from, None, "baml mir").unwrap_err().to_string();
            assert!(error.contains("--project-dir"), "{error}");
            assert_eq!(project.one(from, Some("auth"), "baml run").unwrap(), "auth");
        }
        let here = "packages/auth/baml_src/oauth";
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
            ("apps/web/baml_src/main.baml", MAIN),
        ]);
        assert_eq!(project.one("", None, "baml run").unwrap(), "web");
        assert_eq!(
            find_project_root_from(Some(&project.root())).unwrap(),
            Some(project.root().join("apps/web"))
        );
    }

    #[test]
    fn a_broken_package_does_not_make_the_other_one_the_only_one() {
        let project = Project::new(&[
            ("baml.workspace.toml", ""),
            ("apps/app/baml.toml", "[package]\nname = \"app\"\n"),
            ("apps/app/baml_src/main.baml", MAIN),
            ("packages/auth/baml.toml", "[package]\nname = \"au-th\"\n"),
            ("packages/auth/baml_src/main.baml", MAIN),
        ]);
        let top = project.root();
        assert_eq!(find_project_root_from(Some(&top)).unwrap(), None);
        let error = one_project_root(Some(&top), "baml local recordings query").unwrap_err();
        assert!(error.to_string().contains("name = \"au_th\""), "{error}");

        fs::remove_file(top.join("packages/auth/baml.toml")).unwrap();
        let error = one_project_root(Some(&top), "baml local recordings query").unwrap_err();
        assert!(error.to_string().contains("has no `baml.toml`"), "{error}");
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

    #[test]
    fn a_single_package_can_be_named() {
        let project = Project::new(&[
            ("baml.toml", "[package]\nname = \"app\"\n"),
            ("baml_src/main.baml", MAIN),
        ]);
        assert_eq!(project.many("", &["app"], false).unwrap(), ["app"]);
        assert_eq!(project.many("", &[], true).unwrap(), ["app"]);
        assert_eq!(project.one("", Some("app"), "baml run").unwrap(), "app");
        assert!(project.many("", &["web"], false).is_err());
    }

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

    #[test]
    fn ignored_files_of_a_named_folder_are_never_skipped() {
        let project = Project::new(&[
            ("baml_src/main.baml", MAIN),
            ("baml_src/ignored/old.baml", ""),
            ("baml_src/drafts/a.tmp.baml", ""),
            (".ignore", "ignored\n*.tmp.baml\n"),
        ]);
        for from in ["baml_src/ignored", "baml_src/drafts"] {
            let error = project.error(from);
            assert!(error.contains("`.gitignore`"), "{error}");
        }
    }

    #[test]
    fn the_files_of_a_named_folder_in_a_workspace_are_never_skipped() {
        let project = Project::workspace();
        project.write("apps/app/scratch/other.baml", "");
        let error = project.error("apps/app/scratch");
        assert!(
            error.contains("only reads") && error.contains("a package of their own in `apps/`"),
            "{error}"
        );

        project.write(".ignore", "ignored\n");
        project.write("ignored/old.baml", "");
        let error = project.error("ignored");
        assert!(error.contains("`.gitignore`"), "{error}");
        assert_eq!(project.many("docs", &[], false).unwrap().len(), 3);
    }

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

    #[test]
    fn selected_packages_share_one_database() {
        let project = Project::workspace();
        let packages: Vec<_> = Scope::open(Some(&project.root()))
            .unwrap()
            .many(&PackagesArgs::default())
            .unwrap()
            .into_iter()
            .map(|package| resolve_package(&package).unwrap())
            .collect();
        let (db, roots) = build_db_from_packages(&packages).unwrap();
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
