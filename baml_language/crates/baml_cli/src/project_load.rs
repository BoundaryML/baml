use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use baml_db::{
    BAML_SRC_DIR, BAML_TOML, Dependency, Name, ProjectDatabase, SourceRoot, SourceRootKind,
    SourceRootSpec, discover_baml_files, find_baml_project_root, project_search_dir,
    project_source_root, resolve_project_search_start,
};
use baml_parser::names::{Position, why_refused};

use crate::reporter::Reporter;

/// The source location shape shared by `run`, `pack`, and `playground`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SourceLocation {
    /// A resolved BAML project root discovered by walking up from `from` or cwd.
    Project { root: PathBuf, files: Vec<PathBuf> },
    /// A hermetic single-file source selected through `--file`.
    StandaloneFile { file: PathBuf, root: PathBuf },
}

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

/// Resolve the CLI source location exactly like `baml run` project/file mode.
pub(crate) fn resolve_source_location(
    from: Option<&Path>,
    file: Option<&Path>,
    reporter: Option<&Reporter>,
) -> Result<SourceLocation> {
    validate_file_project_flags(file, from)?;

    if let Some(file) = file {
        let canonical = resolve_standalone_file(file)?;
        let root = canonical
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        return Ok(SourceLocation::StandaloneFile {
            file: canonical,
            root,
        });
    }

    let loaded = match reporter {
        Some(reporter) => load_project_from_reporting(from, reporter)?,
        None => load_project_from(from)?,
    };
    let root = loaded.root().to_path_buf();
    Ok(SourceLocation::Project {
        root,
        files: loaded.files,
    })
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

/// Resolve `from` (or cwd when omitted) and load all discovered `.baml` files
/// into a fresh
/// [`ProjectDatabase`]. Returns the database, the canonical project root,
/// and the list of loaded files. Used by the build/execute commands
/// (`run`/`test`/`generate`/`pack`).
///
/// **`baml.toml` is opt-in.** A directory is a BAML project if it has
/// *either* a `baml.toml` *or* a `baml_src/` directory — `baml.toml` is
/// only needed when you actually use one of its features (dependencies,
/// version locks, `[scripts]`, multiple packages). The two cases:
///
/// - **Manifest present** (`baml.toml`): validated up front (Cargo-style,
///   `[package].name` is mandatory when you write a manifest).
/// - **Manifest-less** (`baml_src/` only): no validation.
///
/// Sources are loaded *only* from `baml_src/`, in both cases. A project with a
/// manifest but no `baml_src/` is an error, and so is an explicit
/// `--project-dir` that is in no project. See [`find_project_root_from`] for
/// which project a path belongs to.
///
/// Standalone single-file callers (`baml run --file …`, `baml pack --file
/// …`) skip this path entirely; they don't need a project at all.
///
/// Callers decide how to surface an empty `files` result.
pub(crate) fn load_project_from(from: Option<&Path>) -> Result<LoadedProject> {
    load_project_from_inner(from, |_| {})
}

/// Variant of [`load_project_from`] that announces each discovered
/// file through the [`Reporter`] as it's loaded — cargo's
/// `   Compiling foo v0.1.0` shape but for source files. The per-file
/// `Loading <path>` flood is verbose-only detail, reachable through
/// [`resolve_source_location`] with a reporter; command code goes through
/// `ProjectSession` instead.
pub(crate) fn load_project_from_reporting(
    from: Option<&Path>,
    reporter: &Reporter,
) -> Result<LoadedProject> {
    load_project_from_inner(from, |path| {
        reporter.spin("Loading", path.display().to_string());
    })
}

/// Lenient counterpart to [`resolve_project_sources`] for introspection
/// sessions: `Ok(None)` when no project root is found (instead of an error),
/// and a present `baml.toml` is read **raw, unvalidated** so a broken
/// manifest does not lock an agent out of introspection.
pub(crate) fn resolve_project_sources_lenient(
    from: Option<&Path>,
) -> Result<Option<ResolvedProject>> {
    let Some(root) = find_project_root_from(from)? else {
        return Ok(None);
    };
    let toml_path = root.join(BAML_TOML);
    let manifest = if toml_path.exists() {
        std::fs::read_to_string(&toml_path).ok()
    } else {
        None
    };
    let (dependencies, dep_edges) = manifest
        .as_deref()
        .and_then(|content| baml_db::manifest::parse(content).ok())
        .and_then(|parsed| resolve_manifest_dependencies(&root, &parsed, true).ok())
        .unwrap_or_default();
    let dep_roots: Vec<&Path> = dependencies.iter().map(|d| d.root.as_path()).collect();
    use rayon::prelude::*;
    let source_root = project_source_root(&root);
    let files = project_files(&root)?
        .into_iter()
        .filter(|path| !is_inside_nested_root(path, &source_root, &dep_roots))
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|path| {
            let content = std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            Ok((path, content))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(ResolvedProject {
        root,
        manifest,
        files,
        dependencies,
        dep_edges,
    }))
}

/// The directory a projectless introspection session roots at (the same
/// fallback [`load_project_or_default`] uses when no project is found).
pub(crate) fn projectless_search_dir(from: Option<&Path>) -> Result<PathBuf> {
    let canonical = resolve_search_start(from)?;
    Ok(project_search_dir(&canonical))
}

/// Read-only/introspection loader: like [`load_project_from`] but **never
/// fails on a missing `baml.toml`**. This is for the commands an agent
/// reaches for first (`run -e` probes; `describe` when it returns with the
/// IDE layer) - the most expensive thing it can do is fail fast and burn a
/// turn, so it always has something to work with.
///
/// 1. Resolve the project like [`load_project_from`], `baml_src/` included.
///    Manifest validation is intentionally skipped: introspection doesn't need
///    a valid `[package].name`, and a malformed manifest shouldn't block it.
/// 2. With no explicit `from` and no `baml.toml` or `baml_src/` in the
///    ancestors, return a **default state** holding only the BAML stdlib
///    (`baml.*`) and zero user files. This makes a stdlib-only `baml run -e`
///    probe work in any directory without recursively loading it.
pub(crate) fn load_project_or_default(from: Option<&Path>) -> Result<LoadedProject> {
    match resolve_project_sources_lenient(from)? {
        // Walk-up or explicit project. Manifest validation is intentionally
        // skipped — introspection doesn't need a valid `[package].name`.
        Some(resolved) => {
            let files = resolved
                .files
                .iter()
                .map(|(path, _)| path.clone())
                .collect();
            let (db, package) = build_db_from_sources(&resolved, |_| {});
            Ok(LoadedProject { db, package, files })
        }
        None => {
            let canonical = resolve_search_start(from)?;
            let root = project_search_dir(&canonical);
            let (db, package) = workspace_db(&root);
            Ok(LoadedProject {
                db,
                package,
                files: Vec::new(),
            })
        }
    }
}

/// Resolve a path suitable for project discovery. When `from` is omitted,
/// discovery starts at the current directory.
fn resolve_search_start(from: Option<&Path>) -> Result<PathBuf> {
    resolve_project_search_start(from).with_context(|| match from {
        Some(from) => format!("could not resolve path: {}", from.display()),
        None => "could not resolve current directory".to_string(),
    })
}

/// The root of the project `from` (or cwd when omitted) belongs to: the folder
/// that owns the nearest `baml.toml`, else the nearest `baml_src/`.
///
/// An explicit `from` is its own project when it has a `baml_src/`, or when it
/// is in no project at all. One with BAML files that the project around it
/// doesn't read is an error, so that those files are never skipped silently.
/// Whether the root does have a `baml_src/` is for [`project_files`] to say.
pub(crate) fn find_project_root_from(from: Option<&Path>) -> Result<Option<PathBuf>> {
    let canonical = resolve_search_start(from)?;
    let Some(explicit_root) = from.map(|_| project_search_dir(&canonical)) else {
        return Ok(find_baml_project_root(&canonical));
    };
    if project_source_root(&explicit_root).is_dir() {
        return Ok(Some(explicit_root));
    }
    let Some(root) = find_baml_project_root(&canonical) else {
        return Ok(Some(explicit_root));
    };
    let source_root = project_source_root(&root);
    let overlaps =
        explicit_root.starts_with(&source_root) || source_root.starts_with(&explicit_root);
    if source_root.is_dir() && !overlaps && !discover_baml_files(&explicit_root).is_empty() {
        anyhow::bail!(
            "the `.baml` files in `{0}` are not in a project: the one around it only reads `{1}/`.\n\
             Move them there, or into `{2}/` to make `{0}` a project of its own.",
            explicit_root.display(),
            source_root.display(),
            project_source_root(&explicit_root).display()
        );
    }
    Ok(Some(root))
}

/// The `.baml` files of the project at `root`, which are in its `baml_src/`.
pub(crate) fn project_files(root: &Path) -> Result<Vec<PathBuf>> {
    let source_root = project_source_root(root);
    if !source_root.is_dir() {
        anyhow::bail!(
            "`{}` has no `{BAML_SRC_DIR}/` folder, which a project's BAML files have to be in.\n\
             Create `{}/` and move the `.baml` files into it.",
            root.display(),
            source_root.display()
        );
    }
    Ok(discover_baml_files(&source_root))
}

fn load_project_from_inner(from: Option<&Path>, on_file: impl Fn(&Path)) -> Result<LoadedProject> {
    let resolved = resolve_project_sources(from)?;
    let files = resolved.files.iter().map(|(p, _)| p.clone()).collect();
    let (db, package) = build_db_from_sources(&resolved, on_file);
    Ok(LoadedProject { db, package, files })
}

/// A project loaded into a database: its package — the `Workspace` root its
/// sources were added under — and those sources' paths in discovery order.
///
/// The package is the project's identity from here on — every query about
/// "the user's package" is asked of it, never of the database — and its root
/// path is the project root the CLI resolved.
#[derive(Debug)]
pub(crate) struct LoadedProject {
    pub(crate) db: ProjectDatabase,
    pub(crate) package: SourceRoot,
    pub(crate) files: Vec<PathBuf>,
}

impl LoadedProject {
    /// The project root: the directory the package's root was added at.
    pub(crate) fn root(&self) -> &Path {
        self.package.path(&self.db)
    }
}

type DepEdge = (String, PathBuf);

/// One resolved local path dependency package loaded from `[dependencies]`.
#[derive(Clone)]
pub(crate) struct ResolvedDependency {
    /// Canonical root directory of the dependency package.
    pub root: PathBuf,
    /// Package self-name (from `[package].name` or directory name fallback).
    pub package_name: String,
    /// Raw `baml.toml` content when present.
    pub manifest: Option<String>,
    /// Discovered `.baml` files in discovery order.
    pub files: Vec<(PathBuf, String)>,
    /// Direct dependency edges `(edge_name, canonical_dep_root)`.
    pub dep_edges: Vec<DepEdge>,
}

/// A resolved project with every source read into memory but no
/// [`ProjectDatabase`] built yet.
///
/// [`build_db_from_sources`] reuses these already-read contents instead of
/// re-reading from disk.
#[derive(Clone)]
pub(crate) struct ResolvedProject {
    /// Canonical project root: the directory holding `baml_src/`, and
    /// `baml.toml` when there is one.
    pub root: PathBuf,
    /// `baml.toml` content when present (already validated).
    pub manifest: Option<String>,
    /// Discovered `.baml` files with contents, in discovery (sorted) order.
    pub files: Vec<(PathBuf, String)>,
    /// Transitive local path dependencies declared via `[dependencies]`.
    pub dependencies: Vec<ResolvedDependency>,
    /// Direct dependency edges `(edge_name, canonical_dep_root)` on the root project.
    pub dep_edges: Vec<DepEdge>,
}

/// Returns `true` when `path` (discovered under `source_root`) falls inside a
/// more specific nested root in `other_roots`. Discovery already stops at a
/// nested `baml.toml`; this covers a dependency without one.
fn is_inside_nested_root(path: &Path, source_root: &Path, other_roots: &[&Path]) -> bool {
    other_roots.iter().any(|&other| {
        other != source_root && other.starts_with(source_root) && path.starts_with(other)
    })
}

fn validate_dependency_edge_name(edge_name: &str, manifest_dir: &Path) -> Result<()> {
    if why_refused(edge_name, Position::Dependency).is_some() {
        anyhow::bail!(
            "dependency name `{edge_name}` in `{}` is reserved",
            manifest_dir.join(BAML_TOML).display()
        );
    }
    Ok(())
}

/// Recursively resolve local path `[dependencies]` declared in `root_manifest`.
fn resolve_manifest_dependencies(
    root_dir: &Path,
    root_manifest: &baml_db::manifest::BamlToml,
    lenient: bool,
) -> Result<(Vec<ResolvedDependency>, Vec<DepEdge>)> {
    if root_manifest.dependencies.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }

    let mut visited: BTreeMap<PathBuf, ResolvedDependency> = BTreeMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root_dir.to_path_buf()];

    #[allow(clippy::too_many_arguments)]
    fn visit_dep(
        root_dir: &Path,
        parent_dir: &Path,
        edge_name: &str,
        rel_path: &str,
        lenient: bool,
        visited: &mut BTreeMap<PathBuf, ResolvedDependency>,
        order: &mut Vec<PathBuf>,
        stack: &mut Vec<PathBuf>,
    ) -> Result<PathBuf> {
        validate_dependency_edge_name(edge_name, parent_dir)?;
        let joined = parent_dir.join(rel_path);
        let canonical = std::fs::canonicalize(&joined).with_context(|| {
            format!(
                "dependency `{edge_name}` path `{rel_path}` (resolved to `{}`) does not exist",
                joined.display()
            )
        })?;
        if !canonical.is_dir() {
            anyhow::bail!(
                "dependency `{edge_name}` path `{}` is not a directory",
                canonical.display()
            );
        }
        if stack.contains(&canonical) {
            anyhow::bail!(
                "dependency cycle detected involving `{edge_name}` (`{}`)",
                canonical.display()
            );
        }
        if visited.contains_key(&canonical) {
            return Ok(canonical);
        }

        stack.push(canonical.clone());
        let outcome = (|| -> Result<ResolvedDependency> {
            let toml_path = canonical.join(BAML_TOML);
            let (manifest_raw, parsed_manifest, package_name) = if toml_path.exists() {
                let content = std::fs::read_to_string(&toml_path)
                    .with_context(|| format!("failed to read {}", toml_path.display()))?;
                let parsed = baml_db::manifest::parse(&content)
                    .with_context(|| format!("failed to parse {}", toml_path.display()))?;
                let name = baml_db::manifest::package_name(&parsed, &toml_path)?;
                baml_db::manifest::reject_stdlib_only_tables(&parsed, &toml_path)?;
                (Some(content), Some(parsed), name)
            } else {
                let fallback = canonical
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(edge_name)
                    .to_string();
                (None, None, fallback)
            };

            let mut dep_edges = Vec::new();
            if let Some(parsed) = &parsed_manifest {
                for (child_edge, spec) in &parsed.dependencies {
                    match visit_dep(
                        root_dir, &canonical, child_edge, &spec.path, lenient, visited, order,
                        stack,
                    ) {
                        Ok(child_root) => dep_edges.push((child_edge.clone(), child_root)),
                        Err(_) if lenient => {}
                        Err(err) => return Err(err),
                    }
                }
            }

            let source_root = project_source_root(&canonical);
            let nested_roots: Vec<&Path> = std::iter::once(root_dir)
                .chain(visited.keys().map(PathBuf::as_path))
                .collect();
            let files = project_files(&canonical)
                .with_context(|| format!("dependency `{edge_name}` can't be loaded"))?
                .into_iter()
                .filter(|path| !is_inside_nested_root(path, &source_root, &nested_roots))
                .map(|path| {
                    let content = std::fs::read_to_string(&path)
                        .with_context(|| format!("failed to read {}", path.display()))?;
                    Ok((path, content))
                })
                .collect::<Result<Vec<_>>>()?;

            Ok(ResolvedDependency {
                root: canonical.clone(),
                package_name,
                manifest: manifest_raw,
                files,
                dep_edges,
            })
        })();
        stack.pop();

        let dep = outcome?;
        visited.insert(canonical.clone(), dep);
        order.push(canonical.clone());
        Ok(canonical)
    }

    let mut root_edges = Vec::new();
    for (edge_name, spec) in &root_manifest.dependencies {
        match visit_dep(
            root_dir,
            root_dir,
            edge_name,
            &spec.path,
            lenient,
            &mut visited,
            &mut order,
            &mut stack,
        ) {
            Ok(dep_root) => root_edges.push((edge_name.clone(), dep_root)),
            Err(_) if lenient => {}
            Err(err) => return Err(err),
        }
    }

    let mut dependencies: Vec<ResolvedDependency> = order
        .into_iter()
        .filter_map(|path| visited.remove(&path))
        .collect();
    // Second pass: if a nested dependency was visited after its enclosing
    // dependency in traversal order, prune its files from the enclosing dep.
    let all_dep_roots: Vec<PathBuf> = dependencies.iter().map(|d| d.root.clone()).collect();
    for dep in &mut dependencies {
        let dep_source_root = project_source_root(&dep.root);
        let other_roots: Vec<&Path> = std::iter::once(root_dir)
            .chain(
                all_dep_roots
                    .iter()
                    .filter(|r| **r != dep.root)
                    .map(PathBuf::as_path),
            )
            .collect();
        dep.files
            .retain(|(path, _)| !is_inside_nested_root(path, &dep_source_root, &other_roots));
    }
    Ok((dependencies, root_edges))
}

/// Resolve the project root, validate the manifest, and read every source
/// file into memory. The strict-path front half of [`load_project_from`].
pub(crate) fn resolve_project_sources(from: Option<&Path>) -> Result<ResolvedProject> {
    let search_start = resolve_search_start(from)?;
    let Some(root) = find_project_root_from(from)? else {
        anyhow::bail!(
            "`{}` doesn't look like it belongs to a BAML project — no `baml.toml` \
             and no `baml_src/` directory found in it or its ancestors.\n\
             add a `baml_src/` directory with your `.baml` files, run `baml init`, \
             or pass `--project-dir <DIR>` to load the project there.",
            search_start.display()
        );
    };

    let toml_path = root.join(BAML_TOML);

    // Manifest validation, Cargo-style: when a `baml.toml` is present it must
    // be valid (`[package].name` mandatory). Failing here — before any source
    // discovery or compilation — gives the same fast feedback as a malformed
    // `Cargo.toml`, rather than crashing several seconds in when a packaging
    // verb tries to use the name. A manifest-less `baml_src/` project skips
    // this: `baml.toml` is opt-in.
    let (manifest, dependencies, dep_edges) = if toml_path.exists() {
        let content = std::fs::read_to_string(&toml_path)
            .with_context(|| format!("failed to read {}", toml_path.display()))?;
        let parsed = baml_db::manifest::parse(&content)
            .with_context(|| format!("failed to parse {}", toml_path.display()))?;
        baml_db::manifest::package_name(&parsed, &toml_path)?;
        baml_db::manifest::reject_stdlib_only_tables(&parsed, &toml_path)?;
        // Unknown keys are advisory, not fatal: a typo (`[scriptz]`,
        // `nmae = ...`) warns rather than silently no-ops, but a
        // forward-compatible manifest still loads.
        for warning in baml_db::manifest::unknown_field_warnings(&parsed) {
            crate::reporter::print_warning(format_args!("{warning}"));
        }
        let (deps, edges) = resolve_manifest_dependencies(&root, &parsed, false)?;
        (Some(content), deps, edges)
    } else {
        (None, Vec::new(), Vec::new())
    };

    // Read sources across worker threads; `collect` on an indexed parallel
    // iterator preserves discovery order, so `FileId` assignment (and with it
    // diagnostic ordering) is identical to a serial read.
    let dep_roots: Vec<&Path> = dependencies.iter().map(|d| d.root.as_path()).collect();
    use rayon::prelude::*;
    let source_root = project_source_root(&root);
    let files = project_files(&root)?
        .into_iter()
        .filter(|path| !is_inside_nested_root(path, &source_root, &dep_roots))
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|path| {
            let content = std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            Ok((path, content))
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(ResolvedProject {
        root,
        manifest,
        files,
        dependencies,
        dep_edges,
    })
}

/// A fresh [`ProjectDatabase`] holding the embedded stdlib and one empty
/// `Workspace` root at `root` (package [`RESERVED_USER_PACKAGE`]) — the one
/// database shape every CLI command compiles in. Returns the workspace root
/// handle so the caller can add files under it.
///
/// This is the single constructor for CLI databases: project loads,
/// standalone `--file` compiles, `-e` expression probes, and the projectless
/// introspection fallback all start here, so they agree on the stdlib and on
/// which root user files belong to.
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
pub(crate) fn build_db_from_sources(
    resolved: &ResolvedProject,
    on_file: impl Fn(&Path),
) -> (ProjectDatabase, SourceRoot) {
    let (mut db, workspace) = workspace_db(&resolved.root);
    // A manifest that does not parse claims nothing: the strict loader has
    // already refused it, and a caller that got this far without one chose
    // to compile anyway.
    if let Some(manifest) = resolved
        .manifest
        .as_deref()
        .and_then(|content| baml_db::manifest::parse(content).ok())
    {
        db.set_claimed_identity(workspace, baml_db::manifest::claimed_identity(&manifest));
    }
    // Register transitive path dependency roots first, then wire dependency edges.
    let mut dep_roots: BTreeMap<PathBuf, SourceRoot> = BTreeMap::new();
    for dep in &resolved.dependencies {
        let Ok(dep_root) = db.add_source_root(
            SourceRootSpec::new(&dep.root, SourceRootKind::Dependency)
                .named(Name::new(&dep.package_name)),
        ) else {
            continue;
        };
        if let Some(manifest) = dep
            .manifest
            .as_deref()
            .and_then(|content| baml_db::manifest::parse(content).ok())
        {
            db.set_claimed_identity(dep_root, baml_db::manifest::claimed_identity(&manifest));
        }
        for (path, _) in &dep.files {
            on_file(path);
        }
        db.add_or_update_files_in(
            dep_root,
            dep.files
                .iter()
                .map(|(path, content)| (path.as_path(), content.as_str())),
        );
        dep_roots.insert(dep.root.clone(), dep_root);
    }
    for dep in &resolved.dependencies {
        let Some(&from_root) = dep_roots.get(&dep.root) else {
            continue;
        };
        for (edge_name, target_path) in &dep.dep_edges {
            if let Some(&target_root) = dep_roots.get(target_path) {
                let _ = db.add_dependency(
                    from_root,
                    Dependency {
                        name: Name::new(edge_name),
                        root: target_root,
                    },
                );
            }
        }
    }
    for (edge_name, target_path) in &resolved.dep_edges {
        if let Some(&target_root) = dep_roots.get(target_path) {
            let _ = db.add_dependency(
                workspace,
                Dependency {
                    name: Name::new(edge_name),
                    root: target_root,
                },
            );
        }
    }

    for (path, _) in &resolved.files {
        on_file(path);
    }
    // Bulk registration: one root-file-list write instead of one per file
    // (the per-file path is O(files²) Vec copies + one salsa revision each).
    db.add_or_update_files_in(
        workspace,
        resolved
            .files
            .iter()
            .map(|(path, content)| (path.as_path(), content.as_str())),
    );
    (db, workspace)
}

/// Read `<root>/baml.toml` and assert it has `[package]` with a `name`
/// field, the way Cargo treats `Cargo.toml`'s `[package].name`. Returns
/// the resolved name as a byproduct so single callers (e.g. pack output
/// naming) can reuse it without re-parsing.
pub(crate) fn validate_baml_toml(toml_path: &Path) -> Result<String> {
    let content = std::fs::read_to_string(toml_path)
        .with_context(|| format!("failed to read {}", toml_path.display()))?;
    let manifest = baml_db::manifest::parse(&content)
        .with_context(|| format!("failed to parse {}", toml_path.display()))?;
    baml_db::manifest::reject_stdlib_only_tables(&manifest, toml_path)?;
    Ok(baml_db::manifest::package_name(&manifest, toml_path)?)
}

/// Resolve the project's name for output-artifact naming (used by `baml
/// pack`). Prefers `[package].name` from `<root>/baml.toml` when a manifest
/// is present (guaranteed valid for any path we've loaded as a project).
/// For a manifest-less `baml_src/` project, falls back to the project
/// directory's name — the way `cargo` names a target after its directory
/// when no explicit name is given.
pub(crate) fn resolve_project_name(from: Option<&Path>) -> Result<String> {
    let search_start = resolve_search_start(from)?;
    let Some(root) = find_project_root_from(from)? else {
        anyhow::bail!(
            "`{}` doesn't look like it belongs to a BAML project — no `baml.toml` \
             and no `baml_src/` directory found in it or its ancestors.",
            search_start.display()
        );
    };
    let toml_path = root.join(BAML_TOML);
    if toml_path.exists() {
        return validate_baml_toml(&toml_path);
    }
    root.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "could not derive a project name from `{}`; pass `-o <PATH>` to name the output.",
                root.display()
            )
        })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    /// A project's files, relative to `root`.
    fn relative_files(files: &[PathBuf], root: &Path) -> Vec<String> {
        files
            .iter()
            .map(|file| {
                let relative = file.strip_prefix(root).unwrap();
                relative.to_string_lossy().replace('\\', "/")
            })
            .collect()
    }

    /// Whichever way a directory without `baml_src/` is named, the one error
    /// says where the files belong, and none of its files are read.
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
            let strict = load_project_from(Some(from)).unwrap_err();
            assert_eq!(strict.to_string(), expected(root));
            let lenient = load_project_or_default(Some(from)).unwrap_err();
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

    /// A folder next to `baml_src/` is in the project, so naming it loads the
    /// project. If it has BAML files, they would be skipped: that is an error.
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
            let strict = load_project_from(Some(&scratch)).unwrap_err();
            assert_eq!(strict.to_string(), expected);
            let lenient = load_project_or_default(Some(&scratch)).unwrap_err();
            assert_eq!(lenient.to_string(), expected);
            fs::remove_file(scratch.join("other.baml")).unwrap();
        }
    }

    /// An explicit folder with a `baml_src/` is that project, also inside one
    /// that has a manifest.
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
        assert_eq!(resolved.root, child);
        assert_eq!(resolved.manifest, None);
        assert_eq!(resolved.files.len(), 1);
        assert_eq!(resolved.files[0].0, child.join("baml_src/oauth/lib.baml"));
    }

    /// A folder in `baml_src/` with its own `baml.toml` is another package.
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

    /// `baml_src/` alone (no `baml.toml`) is a valid manifest-less project:
    /// `baml.toml` is opt-in. Sources load from `baml_src/` only.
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

    /// A manifest-less `baml_src/` project loads *only* `baml_src/` — loose
    /// `.baml` files at the root are NOT slurped, so the discovery stays
    /// bounded and can't trigger the workspace hang.
    #[test]
    fn baml_src_only_ignores_loose_root_files() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();
        // Loose file at the root (no baml.toml) must NOT be discovered.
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

    /// `baml.toml` with no `[package]` table → manifest error at load
    /// time, before any sources are discovered.
    #[test]
    fn rejects_baml_toml_without_package_table() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), "# empty\n").unwrap();
        let err = load_project_from(Some(tmp.path())).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("[package]"), "got: {msg}");
    }

    /// `baml.toml` with `[package]` but no `name` field → likewise.
    #[test]
    fn rejects_baml_toml_with_package_but_no_name() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), "[package]\n").unwrap();
        let err = load_project_from(Some(tmp.path())).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("name"), "got: {msg}");
    }

    /// Empty `[package].name = \"\"` is also rejected.
    #[test]
    fn rejects_baml_toml_with_empty_name() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), "[package]\nname = \"\"\n").unwrap();
        let err = load_project_from(Some(tmp.path())).unwrap_err();
        assert!(format!("{err}").contains("cannot be empty"));
    }

    /// `resolve_project_name` returns `[package].name` when a manifest is
    /// present.
    #[test]
    fn resolve_project_name_uses_package_name() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"my-app\"\n",
        )
        .unwrap();
        assert_eq!(resolve_project_name(Some(tmp.path())).unwrap(), "my-app");
    }

    /// `resolve_project_name` falls back to the directory name for a
    /// manifest-less project (cargo-style), so `baml pack` can name the
    /// artifact without a `baml.toml`.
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
        "[package]\nname = \"test-project\"\n"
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

    // ── load_project_or_default (read-only / introspection path) ────────────

    /// An explicit project without a `baml.toml` is loaded for introspection:
    /// user files and the stdlib are both loaded.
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
        let db = &loaded.db;
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("a.baml"));
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        // The builtin `baml` package is present even with no user files.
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

    /// A manifest-less `baml_src/` project is a real project for introspection,
    /// matching `run`/`pack` discovery.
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

    /// `load_project_or_default` walks up to find an ancestor marker, so
    /// introspection from a subdirectory resolves the enclosing project.
    #[test]
    fn walk_up_finds_ancestor_project() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();
        // A nested directory we invoke from.
        let nested = src.join("nested");
        fs::create_dir(&nested).unwrap();

        let loaded = load_project_or_default(Some(&nested)).unwrap();
        let (root, files) = (loaded.root(), &loaded.files);
        assert_eq!(root, std::fs::canonicalize(tmp.path()).unwrap());
        assert_eq!(files.len(), 1, "got files: {files:?}");
        assert!(files[0].ends_with("main.baml"));
    }

    /// The same walk-up works for manifest-less `baml_src/` projects.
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

    /// Walk-up tolerates a malformed manifest — introspection doesn't need
    /// a valid `[package].name`, unlike the strict `load_project_from` path.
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

        // Strict loader rejects it...
        assert!(load_project_from(Some(tmp.path())).is_err());
        // ...but the introspection loader still loads the files.
        let loaded = load_project_or_default(Some(tmp.path())).unwrap();
        let files = &loaded.files;
        assert_eq!(files.len(), 1, "got files: {files:?}");
    }

    /// `baml.toml` + `baml_src/` project layout: only the `baml_src/`
    /// subdirectory is walked, so stray `.baml` files outside (e.g. a
    /// stale top-level `test_simple.baml`) aren't pulled in.
    #[test]
    fn baml_src_layout_walks_only_baml_src_subtree() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();
        // Loose file at the root should NOT be discovered.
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
        assert_eq!(strict.files.len(), 1, "root files: {:?}", strict.files);
        assert!(strict.files[0].0.ends_with("main.baml"));
        assert_eq!(strict.dependencies.len(), 1);
        assert_eq!(strict.dependencies[0].files.len(), 1);
        assert!(strict.dependencies[0].files[0].0.ends_with("lib.baml"));

        let lenient = resolve_project_sources_lenient(Some(tmp.path()))
            .unwrap()
            .unwrap();
        assert_eq!(
            lenient.files.len(),
            1,
            "lenient root files: {:?}",
            lenient.files
        );
        assert!(lenient.files[0].0.ends_with("main.baml"));

        // The dependency owns its files without a `baml.toml` too.
        fs::remove_file(dep_dir.join("baml.toml")).unwrap();
        let manifest_less = resolve_project_sources(Some(tmp.path())).unwrap();
        assert_eq!(manifest_less.files.len(), 1);
        assert_eq!(manifest_less.dependencies[0].files.len(), 1);

        // Removing root `main.baml` leaves only dependency sources: the root
        // stays empty, yet the session is non-empty because `sub` has sources.
        fs::remove_file(tmp.path().join("baml_src/main.baml")).unwrap();
        let dep_only_session =
            crate::project_session::ProjectSession::open(Some(tmp.path())).unwrap();
        assert!(dep_only_session.resolved.files.is_empty());
        assert!(!dep_only_session.is_empty());

        // Removing the dependency source too makes the session genuinely empty.
        fs::remove_file(dep_dir.join("baml_src/lib.baml")).unwrap();
        let empty_session = crate::project_session::ProjectSession::open(Some(tmp.path())).unwrap();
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

        // Lenient loader skips the invalid `root` edge without panicking and keeps `good`.
        let loaded = load_project_or_default(Some(&app_dir)).unwrap();
        assert_eq!(loaded.files.len(), 1);
    }
}
