//! Everything `--since <REV>` needs from git: project files as they were at
//! `REV` ([`files_at`], for `baml test` priorities),
//! and `baml test` (since `HEAD` unless `--since` or `--all`): run only the tests a change
//! can affect.
//!
//! The change is everything between the commit `REV` names and the working
//! tree: committed, staged, unstaged and untracked (but not ignored) files
//! under the project root. Both revisions of the package are analyzed with
//! `baml_test_impact` in one database of their own, on a thread of their own,
//! while the command compiles and starts the engine; the selection then narrows
//! the registry with `testing.TestRegistry.retain_sites`.
//!
//! Whatever the analysis cannot see runs everything: a changed file under the
//! project root that is not a `.baml` source (`baml.toml`, a prompt asset, …)
//! other than known untracked CLI-generated output, a changed package it
//! depends on, a base revision that does not compile, a merge conflict, or a
//! `.baml` file the project does not load.

use std::{
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow, bail};
use baml_db::baml_compiler2_hir::package::visible_packages;
use baml_test_impact::{
    Assumptions, ImpactGraph, PackageRustImpact, RustImpact, Selection, USES_OTHER_PACKAGES,
};

use crate::{
    project_load::{ResolvedPackage, ResolvedProject, build_db_from_sources},
    rust::impact::{
        DiscoveryInputGuard, RustSinceContext, is_rust_managed_file, narrow_with_tier2,
        tier1_package_impact_with_guard,
    },
};

/// The selection for one `--incremental` run.
pub(crate) struct Impact {
    /// The revision as the user wrote it.
    pub(crate) rev: String,
    pub(crate) selection: Selection,
    /// Whether every test runs only because the package uses others.
    pub(crate) uses_others: bool,
    /// What the project vouched for, which the selection relied on.
    pub(crate) assumptions: Assumptions,
    /// Verified Rust input guards for any packages narrowed via Tier 2
    /// symbol-closure hashing, re-checked when the selection reaches the runner.
    pub(crate) tier2_guards: Vec<DiscoveryInputGuard>,
}

impl Impact {
    /// Re-verify every Tier 2 discovery input guard right before the runner
    /// consumes `self.selection`. If any Rust source, Cargo config, lockfile
    /// entry, or watched file changed after discovery captured its archive,
    /// fall back to running every test so no newly dirty test is pruned.
    pub(crate) fn verify_tier2_freshness(&mut self) {
        if self.tier2_guards.is_empty() || matches!(self.selection, Selection::All { .. }) {
            return;
        }
        if !self
            .tier2_guards
            .iter()
            .all(DiscoveryInputGuard::still_matches)
        {
            self.selection = all("Rust inputs changed after discovery".to_owned());
            self.uses_others = false;
        }
    }
}

/// Start the analysis of the change from `rev` to the working tree.
pub(crate) fn spawn(
    resolved: &ResolvedProject,
    rev: &str,
    assumptions: Assumptions,
    rust_ctx: Option<RustSinceContext>,
) -> std::thread::JoinHandle<Result<Impact>> {
    let resolved = resolved.clone();
    let rev = rev.to_string();
    std::thread::Builder::new()
        .name("baml-test-impact".into())
        // Analysis recurses over syntax trees as deep as the compiler does.
        .stack_size(64 * 1024 * 1024)
        .spawn(move || {
            let baseline = (|| {
                let root = dunce_canonical(&resolved.package.root)?;
                let (top, commit) = resolve(&root, &rev)?;
                Ok::<_, anyhow::Error>((root, top, commit))
            })()
            .with_context(|| format!("could not select the tests changed since `{rev}`"))?;
            let (root, top, commit) = baseline;
            let failed = |err: anyhow::Error| format!("could not compare with `{rev}`: {err:#}");
            let changed = changed_dependency_meta(&resolved, &top, &commit);
            let (uses_others, selection, tier2_guards) = match changed.map_err(&failed) {
                Ok(Some((uses_others, reason))) => (uses_others, all(reason), Vec::new()),
                Ok(None) => {
                    let (selection, tier2_guards) = analyze(
                        &resolved,
                        &rev,
                        &assumptions,
                        rust_ctx.as_ref(),
                        &root,
                        &top,
                        &commit,
                    )
                    .unwrap_or_else(|err| (all(failed(err)), Vec::new()));
                    let uses_others = matches!(&selection, Selection::All { reasons }
                        if reasons.iter().all(|reason| reason == USES_OTHER_PACKAGES));
                    (uses_others, selection, tier2_guards)
                }
                Err(reason) => (false, all(reason), Vec::new()),
            };
            Ok(Impact {
                rev,
                selection,
                uses_others,
                assumptions,
                tier2_guards,
            })
        })
        .expect("spawning a thread")
}

/// How a path differs between the base and the working tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Added,
    Modified,
    Deleted,
}

/// The text of each of `paths` as of `rev`, from the git repository that holds
/// `root`: `None` for a file that did not exist there, or that lies outside
/// the repository's working tree.
pub(crate) fn files_at(
    root: &Path,
    rev: &str,
    paths: impl Iterator<Item = PathBuf>,
) -> Result<HashMap<PathBuf, Option<String>>> {
    let root = dunce_canonical(root)?;
    let (top, commit) = resolve(&root, rev)?;
    let paths: Vec<(PathBuf, Option<String>)> = paths
        .map(|path| {
            let rel = dunce_canonical(&path).ok().and_then(|abs| {
                Some(
                    abs.strip_prefix(&top)
                        .ok()?
                        .to_string_lossy()
                        .replace('\\', "/"),
                )
            });
            (path, rel)
        })
        .collect();
    let blobs = git_blobs(
        &top,
        &commit,
        paths.iter().filter_map(|(_, rel)| rel.as_deref()),
    )?;
    let mut blobs = blobs.into_iter();
    Ok(paths
        .into_iter()
        .map(|(path, rel)| {
            let text = rel
                .and_then(|_| blobs.next().flatten())
                .map(|blob| String::from_utf8_lossy(&blob).into_owned());
            (path, text)
        })
        .collect())
}

/// Whether `root` is in a git repository with a `HEAD` commit, so `baml test`
/// can narrow to the changes since it by default. False without git too.
pub fn head_exists(root: &Path) -> bool {
    resolve(root, "HEAD").is_ok()
}

/// The repository's top level (canonical) and the commit `rev` names.
fn resolve(root: &Path, rev: &str) -> Result<(PathBuf, String)> {
    let top = PathBuf::from(
        String::from_utf8(git(root, &["rev-parse", "--show-toplevel"])?)
            .context("git printed a non-UTF-8 path")?
            .trim_end_matches(['\n', '\r']),
    );
    let top = dunce_canonical(&top)?;
    let commit = String::from_utf8(git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
    )?)
    .context("git printed a non-UTF-8 revision")?
    .trim()
    .to_string();
    if commit.is_empty() {
        bail!("unknown revision `{rev}`");
    }
    Ok((top, commit))
}

enum PackageDiff {
    Fallback(String),
    Analyzed {
        base_files: BTreeMap<PathBuf, String>,
        baml_changed: bool,
        rust_files_changed: bool,
    },
}

fn diff_package_baml(
    pkg: &ResolvedPackage,
    has_rust: bool,
    top: &Path,
    commit: &str,
    rev: &str,
) -> Result<PackageDiff> {
    let root = dunce_canonical(&pkg.root)?;
    let pathspec = root.to_string_lossy().into_owned();
    let head: BTreeMap<PathBuf, &str> = pkg
        .files
        .iter()
        .map(|(path, text)| Ok((dunce_canonical(path)?, text.as_str())))
        .collect::<Result<_>>()?;

    // What git reports as changed. It decides only about files the compiler
    // does not load: the loaded `.baml` files are compared byte for byte
    // below, since git's view of them can differ from what the compiler reads
    // (ignored files, index flags, clean filters, submodules).
    let mut changes: BTreeMap<String, Change> = BTreeMap::new();
    let diff = git(
        top,
        &[
            "--literal-pathspecs",
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            commit,
            "--",
            &pathspec,
        ],
    )?;
    let mut fields = diff.split(|&b| b == 0).filter(|f| !f.is_empty());
    while let Some(status) = fields.next() {
        let path = fields
            .next()
            .ok_or_else(|| anyhow!("git diff printed a status without a path"))?;
        let path = String::from_utf8(path.to_vec()).context("git printed a non-UTF-8 path")?;
        let change = match status.first() {
            Some(b'A') => Change::Added,
            Some(b'M' | b'T') => Change::Modified,
            Some(b'D') => Change::Deleted,
            _ => {
                return Ok(PackageDiff::Fallback(format!(
                    "`{path}` has status `{}` in `git diff`",
                    String::from_utf8_lossy(status)
                )));
            }
        };
        changes.insert(path, change);
    }
    let untracked = git(
        top,
        &[
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            &pathspec,
        ],
    )?;
    for path in untracked.split(|&b| b == 0).filter(|p| !p.is_empty()) {
        let path = String::from_utf8(path.to_vec()).context("git printed a non-UTF-8 path")?;
        // The CLI may write untracked output here even in a clean checkout.
        // Tracked files in the directory still appear in the diff above.
        let absolute = top.join(&path);
        if is_cli_output(&root, &absolute) {
            continue;
        }
        changes.insert(path, Change::Added);
    }
    // The directory the compiler loads `.baml` files from. A deleted `.baml`
    // file under it is a deleted source, compared below; anywhere else, also
    // in a package of its own, it is a file a test could read.
    let source_dir = baml_db::project_source_root(&root);
    let is_source = |path: &Path| {
        path.extension()
            .is_some_and(|extension| extension == "baml")
            && path.starts_with(&source_dir)
            && !path
                .ancestors()
                .skip(1)
                .take_while(|dir| *dir != source_dir)
                .any(|dir| dir.join(baml_db::BAML_TOML).is_file())
    };
    let mut rust_files_changed = false;
    for (path, change) in &changes {
        let absolute = top.join(path);
        if head.contains_key(&absolute) || *change == Change::Deleted && is_source(&absolute) {
            continue;
        }
        // For packages with Rust code, Rust-owned files (`.rs`, `Cargo.toml`,
        // `Cargo.lock`, `build.rs`, `.cargo/**`, `rust-toolchain*`) are tracked
        // precisely by Tier 1 / Tier 2 Rust impact rather than causing an
        // unconditional Selection::All. Still record that a raw Rust file
        // changed so tests with `FsRead` (which may read e.g. `baml_src/lib.rs`
        // directly) are invalidated even if compiled symbols are unchanged.
        if has_rust && is_rust_managed_file(&root, &absolute) {
            rust_files_changed = true;
            continue;
        }
        if path.ends_with(".baml") {
            return Ok(PackageDiff::Fallback(format!(
                "`{path}` changed, but the project does not load it"
            )));
        }
        return Ok(PackageDiff::Fallback(format!(
            "`{path}` changed and is not a `.baml` source"
        )));
    }
    if let Some(reason) = changed_ancestor_attributes(&root, top, commit)? {
        return Ok(PackageDiff::Fallback(reason));
    }
    if let Some(reason) = hidden_edits(top, &pathspec, commit, &head, &changes)? {
        return Ok(PackageDiff::Fallback(reason));
    }

    // The project's files at `commit`.
    let project = root
        .strip_prefix(top)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let tree = git_tree(top, commit, &project)?;
    if let Some((path, _)) = tree.iter().find(|(_, entry)| entry.mode == "160000") {
        return Ok(PackageDiff::Fallback(format!(
            "`{path}` is a submodule, whose changes git does not fully report"
        )));
    }
    let prefix = if project.is_empty() {
        String::new()
    } else {
        format!("{project}/")
    };
    let source_prefix = format!("{prefix}{}/", baml_db::BAML_SRC_DIR);
    if !tree.keys().any(|path| path.starts_with(&source_prefix)) {
        return Ok(PackageDiff::Fallback(format!(
            "`{}/` does not exist at `{rev}`",
            baml_db::BAML_SRC_DIR
        )));
    }

    // The base: each loaded file as it was at `commit`. A loaded file must be
    // a tracked file at `commit` or a new file git reports; anything else
    // (ignored, inside a submodule, reached through a symlink, renamed by case
    // only) has no base git can vouch for.
    let added: std::collections::BTreeSet<&str> = changes
        .iter()
        .filter(|(_, change)| **change == Change::Added)
        .map(|(path, _)| path.as_str())
        .collect();
    let mut base: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut baml_changed = false;
    // (absolute, repo-relative, the loaded text if the compiler loaded it)
    let mut wanted: Vec<(PathBuf, String, Option<&str>)> = Vec::new();
    for (absolute, text) in &head {
        let Ok(rel) = absolute.strip_prefix(top) else {
            return Ok(PackageDiff::Fallback(format!(
                "`{}` is loaded from outside the repository",
                absolute.display()
            )));
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        match tree.get(&rel) {
            Some(entry) if entry.kind == "blob" && entry.mode != "120000" => {
                wanted.push((absolute.clone(), rel, Some(*text)));
            }
            Some(_) => {
                return Ok(PackageDiff::Fallback(format!(
                    "`{rel}` is loaded but is not a file at `{rev}`"
                )));
            }
            None if added.contains(rel.as_str()) => baml_changed = true,
            None => {
                return Ok(PackageDiff::Fallback(format!(
                    "`{rel}` is loaded, but git does not track it or report it as new"
                )));
            }
        }
        base.insert(absolute.clone(), (*text).to_string());
    }
    // Deleted sources: `.baml` files at `commit`, under the source directory,
    // that are gone from the working tree.
    for (rel, entry) in &tree {
        if rel.ends_with(".baml") && rel.starts_with(&source_prefix) && entry.kind == "blob" {
            let absolute = top.join(rel);
            if std::fs::symlink_metadata(&absolute).is_err() {
                wanted.push((absolute, rel.clone(), None));
            }
        }
    }
    // `cat-file --batch` frames requests by newline.
    if let Some((_, rel, _)) = wanted.iter().find(|(_, rel, _)| rel.contains('\n')) {
        return Ok(PackageDiff::Fallback(format!(
            "`{}` has a newline in its name",
            rel.escape_debug()
        )));
    }
    let blobs = git_blobs(top, commit, wanted.iter().map(|(_, rel, _)| rel.as_str()))?;
    for ((absolute, rel, loaded), blob) in wanted.into_iter().zip(blobs) {
        let Some(blob) = blob else {
            return Ok(PackageDiff::Fallback(format!(
                "`{rel}` is missing from `{rev}`"
            )));
        };
        // Compare with the text the engine compiled, not a fresh disk read:
        // the file may have changed on disk since it was loaded.
        if loaded.is_some_and(|text| text.as_bytes() == blob.as_slice()) {
            continue;
        }
        let Ok(text) = String::from_utf8(blob) else {
            return Ok(PackageDiff::Fallback(format!(
                "`{rel}` is not UTF-8 at `{rev}`"
            )));
        };
        baml_changed = true;
        base.insert(absolute, text);
    }
    for absolute in head.keys() {
        if !base.contains_key(absolute) {
            baml_changed = true;
        }
    }
    // New files are not in the base.
    base.retain(|absolute, _| {
        absolute
            .strip_prefix(top)
            .map(|rel| !added.contains(rel.to_string_lossy().replace('\\', "/").as_str()))
            .unwrap_or(true)
    });

    Ok(PackageDiff::Analyzed {
        base_files: base,
        baml_changed,
        rust_files_changed,
    })
}

fn analyze(
    resolved: &ResolvedProject,
    rev: &str,
    assumptions: &Assumptions,
    rust_ctx: Option<&RustSinceContext>,
    _root: &Path,
    top: &Path,
    commit: &str,
) -> Result<(Selection, Vec<DiscoveryInputGuard>)> {
    let (mut db, package) = build_db_from_sources(resolved)?;

    // Map each package's canonical root directory to its SourceRoot in `db`.
    let mut root_by_dir: HashMap<PathBuf, baml_db::SourceRoot> = HashMap::new();
    for &sr in visible_packages(&db, package) {
        if sr.kind(&db) == baml_db::SourceRootKind::Stdlib {
            continue;
        }
        if let Ok(dir) = dunce_canonical(db.root_directory(sr)) {
            root_by_dir.insert(dir, sr);
        }
    }

    // When `rust_ctx` is `None` (VM mode, e.g. default `baml test --list`),
    // enforce strictly read-only (`--locked --offline`) Cargo discovery so VM
    // callers never trigger rustup installs, `Cargo.lock` writes, or network
    // fetches.
    let rust_opts = rust_ctx.map_or(
        crate::rust::RustOptions {
            locked: true,
            offline: true,
            ..Default::default()
        },
        |ctx| ctx.rust,
    );
    let mut rust_impact = RustImpact::default();
    let mut base_updates: Vec<(baml_db::SourceRoot, BTreeMap<PathBuf, String>)> = Vec::new();
    let mut any_baml_changed = false;
    let mut any_rust_files_changed = false;
    let mut tier2_guards = Vec::new();

    for pkg in std::iter::once(&resolved.package).chain(resolved.dependencies.iter()) {
        let pkg_root = dunce_canonical(&pkg.root)?;
        let Some(&sr) = root_by_dir.get(&pkg_root) else {
            return Ok((
                all(format!(
                    "the package `{}` could not be matched to a loaded source root",
                    pkg.name
                )),
                Vec::new(),
            ));
        };
        let has_rust = crate::rust::has_rust(&db, sr).unwrap_or(false);
        match diff_package_baml(pkg, has_rust, top, commit, rev)? {
            PackageDiff::Fallback(reason) => return Ok((all(reason), Vec::new())),
            PackageDiff::Analyzed {
                base_files,
                baml_changed,
                rust_files_changed,
            } => {
                any_rust_files_changed |= rust_files_changed;
                if baml_changed {
                    any_baml_changed = true;
                    base_updates.push((sr, base_files));
                }
            }
        }
        if has_rust {
            let home = crate::rust::home_of(&db, sr);
            let target_triple = rust_ctx
                .map_or_else(crate::native_link::host_target_triple, |ctx| {
                    ctx.target_triple.clone()
                });
            let (pkg_impact, tier1_guard) = tier1_package_impact_with_guard(
                &db,
                sr,
                &pkg_root,
                &home.dir,
                top,
                commit,
                &target_triple,
                rust_opts,
            );
            if pkg_impact != PackageRustImpact::Clean {
                rust_impact.packages.insert(sr, pkg_impact);
            } else if let Some(guard) = tier1_guard {
                tier2_guards.push(guard);
            }
        }
    }

    // Capture Tier 1 dirtiness BEFORE Tier 2 narrowing: a comment-only edit in
    // a sibling path crate can be narrowed to `Clean` by Tier 2 while still
    // modifying the raw file observed by BAML tests with `FsRead`.
    let tier1_rust_dirty = !rust_impact.is_empty();

    // Tier 2: if a native test run has a cached baseline symbol-hash snapshot
    // for `commit`, narrow any Tier-1 `DirtyAll` packages to the exact BAML
    // items whose compiled machine-code / shared-static closure changed.
    if let Some(ctx) = rust_ctx
        && tier1_rust_dirty
    {
        tier2_guards.extend(narrow_with_tier2(
            &db,
            package,
            top,
            commit,
            ctx,
            &mut rust_impact,
        ));
    }

    // Any raw edit to a Rust-managed file (even a comment-only edit where
    // Tier 2 returns `Clean`) or any dirty Tier-1 Rust input can be observed by
    // tests with `FsRead` (e.g. `baml.fs.read("../sibling/src/lib.rs")`).
    let rust_sources_changed = any_rust_files_changed || tier1_rust_dirty;

    // The graph walks every body on this thread; infer them in parallel first.
    // (The base revision's are inferred by the compile check below.)
    baml_db::prime_inference_parallel(&db);
    let mut head_snapshot = ImpactGraph::build_with_rust(&db, package, &rust_impact).snapshot();
    if !any_baml_changed {
        if !rust_sources_changed {
            // Nothing changed in BAML or Rust, but tests that read environment
            // variables still run: the head compared with itself selects them.
            return Ok((
                baml_test_impact::select(&head_snapshot, &head_snapshot, assumptions),
                tier2_guards,
            ));
        }
        let base_snapshot = ImpactGraph::build(&db, package).snapshot();
        if head_snapshot.sources == base_snapshot.sources {
            head_snapshot.sources =
                baml_test_impact::Fingerprint(head_snapshot.sources.0.wrapping_add(1));
        }
        return Ok((
            baml_test_impact::select(&base_snapshot, &head_snapshot, assumptions),
            tier2_guards,
        ));
    }
    for (sr, base_files) in &base_updates {
        if let Err(invalid) = db.set_root_files(
            *sr,
            base_files
                .iter()
                .map(|(path, text)| (path.as_path(), text.as_str())),
        ) {
            return Ok((all(format!("{invalid} at `{rev}`")), Vec::new()));
        }
    }
    if baml_db::CheckedWorld::collect(&db, package).is_err() {
        return Ok((
            all(format!("the project does not compile at `{rev}`")),
            Vec::new(),
        ));
    }
    let base_snapshot = ImpactGraph::build(&db, package).snapshot();
    if rust_sources_changed && head_snapshot.sources == base_snapshot.sources {
        head_snapshot.sources =
            baml_test_impact::Fingerprint(head_snapshot.sources.0.wrapping_add(1));
    }
    Ok((
        baml_test_impact::select(&base_snapshot, &head_snapshot, assumptions),
        tier2_guards,
    ))
}

/// Whether `file` is something the CLI itself writes below the package `root`
/// (or its workspace home).
fn is_cli_output(root: &Path, file: &Path) -> bool {
    let home = crate::project_load::baml_home(root);
    let home = dunce_canonical(&home).unwrap_or(home);
    let rust_dir = home.join(".baml/rust");
    if file.starts_with(&rust_dir) {
        return true;
    }
    let telemetry_dir = home.join(".baml/btel");
    file.starts_with(telemetry_dir.join("recordings"))
        || file.starts_with(telemetry_dir.join("cas"))
        || file.strip_prefix(&telemetry_dir).is_ok_and(|file| {
            matches!(
                file.to_str(),
                Some(
                    "query.sqlite"
                        | "query.sqlite-wal"
                        | "query.sqlite-shm"
                        | "query.sqlite-journal"
                )
            )
        })
}

/// Checks workspace manifest edits and verifies every dependency package lies
/// inside the git repository so `analyze` can diff its sources directly.
///
/// Returns `(uses_others, reason)`.
fn changed_dependency_meta(
    resolved: &ResolvedProject,
    top: &Path,
    commit: &str,
) -> Result<Option<(bool, String)>> {
    if let Some(workspace) = &resolved.workspace
        && let Some(hit) = changed_workspace_manifest(resolved, workspace, top, commit)?
    {
        return Ok(Some(hit));
    }
    for dependency in &resolved.dependencies {
        let folder = dunce_canonical(&dependency.root)?;
        if !folder.starts_with(top) {
            return Ok(Some((
                true,
                format!(
                    "the dependency `{}` is outside the repository",
                    dependency.name
                ),
            )));
        }
    }
    Ok(None)
}

/// Checks whether changes in `baml.workspace.toml` since `commit` can affect
/// `resolved`:
/// - Any addition, deletion, parse failure, or change outside `[dependencies]`
///   (such as `[toolchain]`, `[rust]`, or unrecognized top-level keys) affects
///   every workspace package.
/// - A change inside `[dependencies]` only affects `resolved` when one of the
///   changed keys is referenced with `{ workspace = true }` by `resolved` or
///   transitively by one of its dependencies in the same workspace.
fn changed_workspace_manifest(
    resolved: &ResolvedProject,
    workspace: &Path,
    top: &Path,
    commit: &str,
) -> Result<Option<(bool, String)>> {
    let workspace_root = dunce_canonical(workspace)?;
    let manifest = workspace_root.join(baml_db::BAML_WORKSPACE_TOML);
    // A package's repository may be a submodule of the workspace's.
    let Ok(rel) = manifest.strip_prefix(top) else {
        return Ok(Some((
            false,
            format!(
                "`{}` is outside the repository",
                baml_db::BAML_WORKSPACE_TOML
            ),
        )));
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    if rel.contains('\n') {
        return Ok(Some((
            false,
            format!("`{}` has a newline in its name", rel.escape_debug()),
        )));
    }
    let head_bytes = match std::fs::symlink_metadata(&manifest) {
        Ok(meta) if meta.is_file() => std::fs::read(&manifest)?,
        _ => {
            return Ok(Some((false, format!("`{rel}` is not a regular file"))));
        }
    };
    let base_bytes = git_blobs(top, commit, std::iter::once(rel.as_str()))?
        .into_iter()
        .next()
        .flatten();
    let Some(base_bytes) = base_bytes else {
        return Ok(Some((
            false,
            format!("`{rel}` did not exist at the base commit"),
        )));
    };
    if head_bytes == base_bytes {
        return Ok(None);
    }
    let (Ok(base_text), Ok(head_text)) = (
        std::str::from_utf8(&base_bytes),
        std::str::from_utf8(&head_bytes),
    ) else {
        return Ok(Some((false, format!("`{rel}` is not valid UTF-8"))));
    };
    let (Ok(base), Ok(head)) = (
        baml_db::manifest::parse_workspace(base_text),
        baml_db::manifest::parse_workspace(head_text),
    ) else {
        return Ok(Some((
            false,
            format!("`{rel}` changed and could not be parsed at both revisions"),
        )));
    };
    if base.toolchain != head.toolchain {
        return Ok(Some((false, format!("`[toolchain]` changed in `{rel}`"))));
    }
    if base.rust != head.rust {
        return Ok(Some((false, format!("`[rust]` changed in `{rel}`"))));
    }
    if base.unknown != head.unknown {
        return Ok(Some((
            false,
            format!("`{rel}` changed outside `[dependencies]`"),
        )));
    }

    let changed_keys: std::collections::BTreeSet<&str> = base
        .dependencies
        .keys()
        .chain(head.dependencies.keys())
        .map(String::as_str)
        .filter(
            |key| match (base.dependencies.get(*key), head.dependencies.get(*key)) {
                (Some(a), Some(b)) => !dependency_spec_equal(a, b),
                _ => true,
            },
        )
        .collect();
    if changed_keys.is_empty() {
        return Ok(None);
    }

    for package in std::iter::once(&resolved.package).chain(resolved.dependencies.iter()) {
        let in_this_workspace =
            baml_db::workspace::locate(&baml_db::workspace::NativeFiles, &package.root)
                .workspace
                .and_then(|dir| dunce_canonical(&dir).ok())
                .is_some_and(|dir| dir == workspace_root);
        if !in_this_workspace {
            continue;
        }
        let manifest_path = package.root.join(baml_db::BAML_TOML);
        let Ok(text) = std::fs::read_to_string(&manifest_path) else {
            return Ok(Some((
                true,
                format!(
                    "`{rel}` changed and `{}` could not be read",
                    manifest_path.display()
                ),
            )));
        };
        let Ok(parsed) = baml_db::manifest::parse(&text) else {
            return Ok(Some((
                true,
                format!(
                    "`{rel}` changed and `{}` could not be parsed",
                    manifest_path.display()
                ),
            )));
        };
        for (key, spec) in &parsed.dependencies {
            if spec.workspace == Some(true) && changed_keys.contains(key.as_str()) {
                return Ok(Some((
                    true,
                    format!("workspace dependency `{key}` changed in `{rel}`"),
                )));
            }
        }
    }
    Ok(None)
}

fn dependency_spec_equal(
    a: &baml_db::manifest::DependencySpec,
    b: &baml_db::manifest::DependencySpec,
) -> bool {
    a.workspace == b.workspace
        && a.unknown == b.unknown
        && a.path.as_deref().map(normalize_rel_path) == b.path.as_deref().map(normalize_rel_path)
}

fn normalize_rel_path(path: &str) -> PathBuf {
    use std::path::Component;
    // Drop harmless `./` components while preserving `..`, because collapsing
    // `foo/..` lexically is unsound when `foo` is a symlink.
    Path::new(path)
        .components()
        .filter(|component| !matches!(component, Component::CurDir))
        .collect()
}

/// A nested project inherits attributes from its ancestors, which are outside
/// the project diff. Read the files directly so untracked rules are covered too.
fn changed_ancestor_attributes(root: &Path, top: &Path, commit: &str) -> Result<Option<String>> {
    let paths: Vec<_> = root
        .ancestors()
        .skip(1)
        .map_while(|dir| dir.strip_prefix(top).ok())
        .map(|dir| {
            dir.join(".gitattributes")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    if paths.is_empty() {
        return Ok(None);
    }
    if let Some(path) = paths.iter().find(|path| path.contains('\n')) {
        return Ok(Some(format!(
            "`{}` has a newline in its name",
            path.escape_debug()
        )));
    }
    let base = git_blobs(top, commit, paths.iter().map(String::as_str))?;
    for (path, base) in paths.into_iter().zip(base) {
        let absolute = top.join(&path);
        let current = match std::fs::symlink_metadata(&absolute) {
            Ok(meta) if meta.is_file() => Some(std::fs::read(&absolute)?),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
            Ok(_) => return Ok(Some(format!("`{path}` is not a regular file"))),
        };
        let unchanged = match (current.as_deref(), base.as_deref()) {
            (Some(current), Some(base)) => attribute_lines(current).eq(attribute_lines(base)),
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            return Ok(Some(format!(
                "`{path}` changed the project's Git attributes"
            )));
        }
    }
    Ok(None)
}

fn attribute_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|&byte| byte == b'\n').map(|line| {
        line.strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"))
            .unwrap_or(line)
    })
}

/// Why git may not report an edit to a file the compiler does not load:
/// `assume-unchanged` and `skip-worktree` index flags (sparse checkouts set
/// the latter), and clean conversion. Compare bytes when Git can normalize
/// line endings or recode text. Loaded files are compared separately.
fn hidden_edits(
    top: &Path,
    pathspec: &str,
    commit: &str,
    loaded: &BTreeMap<PathBuf, &str>,
    changes: &BTreeMap<String, Change>,
) -> Result<Option<String>> {
    let listing = git(
        top,
        &[
            "--literal-pathspecs",
            "ls-files",
            "-v",
            "-z",
            "--",
            pathspec,
        ],
    )?;
    let mut paths = Vec::new();
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let Some((&tag, rest)) = entry.split_first() else {
            continue;
        };
        let path = String::from_utf8_lossy(rest.strip_prefix(b" ").unwrap_or(rest)).into_owned();
        let absolute = top.join(&path);
        if loaded.contains_key(&absolute) || changes.contains_key(&path) {
            continue;
        }
        if tag.is_ascii_lowercase() || tag == b'S' {
            return Ok(Some(format!(
                "`{path}` is marked assume-unchanged or skip-worktree, so git does not report its edits"
            )));
        }
        paths.push(path);
    }
    if paths.is_empty() {
        return Ok(None);
    }
    let autocrlf = git_command(top)
        .args(["config", "--get", "core.autocrlf"])
        .output()?;
    let normalizes_text = match autocrlf.status.code() {
        Some(0) => matches!(
            String::from_utf8_lossy(&autocrlf.stdout)
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "true" | "yes" | "on" | "1" | "input"
        ),
        Some(1) => false,
        _ => bail!("`git config --get core.autocrlf` failed"),
    };
    let mut child = git_command(top)
        .args([
            "check-attr",
            "-z",
            "--stdin",
            "filter",
            "ident",
            "text",
            "eol",
            "working-tree-encoding",
            "crlf",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run git")?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        for path in paths {
            stdin.write_all(path.as_bytes())?;
            stdin.write_all(&[0])?;
        }
        Ok(())
    });
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .expect("piped stdout")
        .read_to_end(&mut output)?;
    writer
        .join()
        .map_err(|_| anyhow!("the git writer thread panicked"))??;
    if !child.wait()?.success() {
        bail!("`git check-attr` failed");
    }
    let fields: Vec<&[u8]> = output.split(|&b| b == 0).collect();
    let mut converted = std::collections::BTreeSet::new();
    for triple in fields.chunks(3) {
        let [path, attribute, value] = triple else {
            continue;
        };
        let active = !matches!(*value, b"unspecified" | b"unset");
        if active && matches!(*attribute, b"filter" | b"ident") {
            return Ok(Some(format!(
                "`{}` has the git attribute `{}`, so git compares converted content",
                String::from_utf8_lossy(path),
                String::from_utf8_lossy(attribute)
            )));
        }
        if active || (*attribute == b"text" && *value == b"unspecified" && normalizes_text) {
            converted.insert(std::str::from_utf8(path).context("git printed a non-UTF-8 path")?);
        }
    }
    for path in converted {
        if !matches_base_checkout(top, commit, path)? {
            return Ok(Some(format!(
                "`{path}` differs byte for byte despite Git's text conversion"
            )));
        }
    }
    Ok(None)
}

/// Compare with the bytes Git would check out from this revision using the
/// current attributes. Stream one file at a time and stop at the first mismatch.
fn matches_base_checkout(top: &Path, commit: &str, path: &str) -> Result<bool> {
    let path_on_disk = top.join(path);
    if !std::fs::symlink_metadata(&path_on_disk).is_ok_and(|meta| meta.is_file()) {
        return Ok(false);
    }
    let mut file = std::fs::File::open(path_on_disk)?;
    let mut child = git_command(top)
        .args(["cat-file", "--filters", &format!("{commit}:{path}")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run git cat-file")?;
    let mut expected = child.stdout.take().expect("piped stdout");
    let mut checkout = [0; 8192];
    let mut worktree = [0; 8192];
    let result = (|| -> std::io::Result<bool> {
        loop {
            let n = expected.read(&mut checkout)?;
            if n == 0 {
                return Ok(file.read(&mut worktree[..1])? == 0);
            }
            if let Err(err) = file.read_exact(&mut worktree[..n]) {
                return if err.kind() == std::io::ErrorKind::UnexpectedEof {
                    Ok(false)
                } else {
                    Err(err)
                };
            }
            if checkout[..n] != worktree[..n] {
                return Ok(false);
            }
        }
    })();
    drop(expected);
    if !matches!(result, Ok(true)) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    Ok(result? && status.success())
}

/// One entry of a tree at a commit.
struct TreeEntry {
    mode: String,
    kind: String,
}

/// Every file of `commit` under `project` (relative to the top level; empty
/// for the whole repository), by path relative to the top level.
fn git_tree(top: &Path, commit: &str, project: &str) -> Result<BTreeMap<String, TreeEntry>> {
    let mut args = vec!["ls-tree", "-r", "-z", "--full-tree", commit];
    if !project.is_empty() {
        args.extend(["--", project]);
    }
    let listing = git(top, &args)?;
    let mut tree = BTreeMap::new();
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8(entry.to_vec()).context("git printed a non-UTF-8 path")?;
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| anyhow!("unexpected `git ls-tree` output: {entry}"))?;
        let mut parts = meta.split(' ');
        let (Some(mode), Some(kind)) = (parts.next(), parts.next()) else {
            bail!("unexpected `git ls-tree` output: {entry}");
        };
        tree.insert(
            path.to_string(),
            TreeEntry {
                mode: mode.to_string(),
                kind: kind.to_string(),
            },
        );
    }
    Ok(tree)
}

fn all(reason: String) -> Selection {
    Selection::All {
        reasons: vec![reason],
    }
}

/// `path`, canonical, without the `\\?\` prefix Windows adds.
fn dunce_canonical(path: &Path) -> Result<PathBuf> {
    let canonical = std::fs::canonicalize(path)
        .with_context(|| format!("could not resolve {}", path.display()))?;
    #[cfg(windows)]
    {
        let text = canonical.to_string_lossy();
        if let Some(stripped) = text.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(stripped));
        }
    }
    Ok(canonical)
}

/// Variables that point git at a repository other than the one `-C` names
/// (`git rev-parse --local-env-vars`). A hook for repository A that runs
/// `baml test --project-dir B` inherits them and would make git read A.
const GIT_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// `git -C dir`, isolated from the caller's repository environment.
fn git_command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir);
    for var in GIT_LOCAL_ENV_VARS {
        command.env_remove(var);
    }
    command
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = git_command(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("could not run git")?;
    // `rev-parse --verify --quiet` reports a bad revision by exiting 1 with
    // no output; the caller reads the empty output.
    if !output.status.success() && !(args.contains(&"--quiet") && output.stderr.is_empty()) {
        bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

/// The contents of `paths` (relative to the repository's top level) at
/// `commit`, in order, through one `git cat-file --batch`; `None` for a path
/// the commit does not have.
fn git_blobs<'a>(
    top: &Path,
    commit: &str,
    paths: impl Iterator<Item = &'a str>,
) -> Result<Vec<Option<Vec<u8>>>> {
    let requests: Vec<String> = paths.map(|path| format!("{commit}:{path}\n")).collect();
    let expected = requests.len();
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = git_command(top)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run git")?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        for request in requests {
            stdin.write_all(request.as_bytes())?;
        }
        Ok(())
    });
    let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut blobs = Vec::new();
    let mut header = String::new();
    loop {
        header.clear();
        if stdout.read_line(&mut header)? == 0 {
            break;
        }
        let header = header.trim_end();
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            blobs.push(None);
            continue;
        }
        let mut parts = header.split(' ');
        let (_oid, kind, size) = (parts.next(), parts.next(), parts.next());
        let size: usize = size
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| anyhow!("unexpected `git cat-file` output: {header}"))?;
        let mut blob = vec![0; size];
        stdout.read_exact(&mut blob)?;
        let mut newline = [0; 1];
        stdout.read_exact(&mut newline)?;
        blobs.push((kind == Some("blob")).then_some(blob));
    }
    writer
        .join()
        .map_err(|_| anyhow!("the git writer thread panicked"))??;
    let status = child.wait()?;
    if !status.success() || blobs.len() != expected {
        bail!("`git cat-file --batch` failed");
    }
    Ok(blobs)
}
