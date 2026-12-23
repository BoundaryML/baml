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
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow, bail};
use baml_db::{
    ProjectDatabase, SourceRoot, SourceRootKind, baml_compiler2_hir::package::visible_packages,
};
use baml_test_impact::{
    Assumptions, ImpactGraph, PackageRustImpact, RustImpact, Selection, StaticTestFacts,
    USES_OTHER_PACKAGES, WorkspaceImpactGraph,
};
use rayon::prelude::*;

use crate::{
    project_load::{
        ResolvedPackage, ResolvedProject, build_db_from_packages, build_db_from_sources,
    },
    rust::impact::{
        DiscoveryInputGuard, RustSinceContext, is_rust_managed_file, narrow_with_tier2,
        narrow_with_tier2_roots, tier1_package_impact_with_guard,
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

/// Request to analyze incremental test impact for one target package in a
/// shared workspace [`ProjectDatabase`].
pub(crate) struct PackageImpactRequest {
    pub(crate) root: SourceRoot,
    pub(crate) resolved: ResolvedProject,
    pub(crate) rev: String,
    pub(crate) assumptions: Assumptions,
    pub(crate) rust_ctx: Option<RustSinceContext>,
}

/// Workspace-wide incremental impact result for `1..N` target packages.
pub(crate) struct WorkspaceImpactResult {
    pub(crate) per_package: HashMap<SourceRoot, Impact>,
    /// Per-package baseline-resolution errors (e.g. unknown `--since` rev),
    /// kept isolated so one package's invalid baseline fails only that package
    /// rather than aborting unrelated packages in `--fail-fast=off` workspace runs.
    pub(crate) per_package_errors: HashMap<SourceRoot, anyhow::Error>,
    pub(crate) static_facts: HashMap<SourceRoot, StaticTestFacts>,
}

/// One shared git pass per `(repo_top, baseline_commit)` scoped to all active
/// package roots in that repository.
struct RepoDiff {
    top: PathBuf,
    commit: String,
    /// `git diff --name-status --no-renames -z <commit>` entries.
    changes: BTreeMap<String, Change>,
    /// Any unexpected git diff status codes (e.g. unmerged `U`), keyed by path.
    bad_statuses: BTreeMap<String, String>,
    /// `git ls-files --others --exclude-standard -z` entries.
    untracked: Vec<String>,
    /// `git ls-files -v -z` status byte per repo-relative path.
    index_flags: BTreeMap<String, u8>,
    /// Whether `core.autocrlf` normalizes text line endings.
    normalizes_text: bool,
    /// `git ls-tree -r -z --full-tree <commit>` entries for all package dirs.
    tree: BTreeMap<String, TreeEntry>,
    /// Cached `git check-attr` results across tracked files in this repo pass.
    checked_attrs: HashMap<String, CheckedAttr>,
    /// Raw byte paths that could not be decoded as UTF-8 from `git diff`,
    /// `git ls-files`, or `git ls-tree`. Kept package-scoped so a non-UTF-8
    /// filename inside one package only forces fallback for that package.
    non_utf8_paths: Vec<Vec<u8>>,
}

#[derive(Clone, Debug)]
enum CheckedAttr {
    FilterOrIdent(String),
    Converted,
}

impl RepoDiff {
    fn compute(top: &Path, commit: &str, pkg_rel_paths: &[String]) -> Result<Self> {
        let whole_repo = pkg_rel_paths.is_empty() || pkg_rel_paths.iter().any(String::is_empty);

        // 1. `git diff --name-status --no-renames -z <commit> [-- <pkgs...>]`
        let mut diff_args: Vec<&str> = vec![
            "--literal-pathspecs",
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            commit,
        ];
        if !whole_repo {
            diff_args.push("--");
            diff_args.extend(pkg_rel_paths.iter().map(String::as_str));
        }
        let diff = git(top, &diff_args)?;
        let mut changes = BTreeMap::new();
        let mut bad_statuses = BTreeMap::new();
        let mut non_utf8_paths = Vec::new();
        let mut fields = diff.split(|&b| b == 0).filter(|f| !f.is_empty());
        while let Some(status) = fields.next() {
            let path = fields
                .next()
                .ok_or_else(|| anyhow!("git diff printed a status without a path"))?;
            let Ok(path) = String::from_utf8(path.to_vec()) else {
                non_utf8_paths.push(path.to_vec());
                continue;
            };
            match status.first() {
                Some(b'A') => {
                    changes.insert(path, Change::Added);
                }
                Some(b'M' | b'T') => {
                    changes.insert(path, Change::Modified);
                }
                Some(b'D') => {
                    changes.insert(path, Change::Deleted);
                }
                _ => {
                    bad_statuses.insert(path, String::from_utf8_lossy(status).into_owned());
                }
            }
        }

        // 2. `git ls-files --others --exclude-standard -z [-- <pkgs...>]`
        let mut untracked_args: Vec<&str> = vec![
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
        ];
        if !whole_repo {
            untracked_args.push("--");
            untracked_args.extend(pkg_rel_paths.iter().map(String::as_str));
        }
        let untracked_bytes = git(top, &untracked_args)?;
        let mut untracked = Vec::new();
        for raw in untracked_bytes.split(|&b| b == 0).filter(|p| !p.is_empty()) {
            match String::from_utf8(raw.to_vec()) {
                Ok(path) => untracked.push(path),
                Err(_) => non_utf8_paths.push(raw.to_vec()),
            }
        }

        // 3. `git ls-files -v -z [-- <pkgs...>]`
        let mut index_args: Vec<&str> = vec!["--literal-pathspecs", "ls-files", "-v", "-z"];
        if !whole_repo {
            index_args.push("--");
            index_args.extend(pkg_rel_paths.iter().map(String::as_str));
        }
        let listing = git(top, &index_args)?;
        let mut index_flags = BTreeMap::new();
        for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            let Some((&tag, rest)) = entry.split_first() else {
                continue;
            };
            let raw_path = rest.strip_prefix(b" ").unwrap_or(rest);
            let Ok(path) = String::from_utf8(raw_path.to_vec()) else {
                non_utf8_paths.push(raw_path.to_vec());
                continue;
            };
            index_flags.insert(path, tag);
        }

        // 4. `git config --get core.autocrlf`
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

        // 5. `git ls-tree -r -z --full-tree <commit> [-- <pkgs...>]`
        let mut tree_args: Vec<&str> = vec!["ls-tree", "-r", "-z", "--full-tree", commit];
        if !whole_repo {
            tree_args.push("--");
            tree_args.extend(pkg_rel_paths.iter().map(String::as_str));
        }
        let tree_listing = git(top, &tree_args)?;
        let mut tree = BTreeMap::new();
        for entry in tree_listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            let Some(tab_pos) = entry.iter().position(|&b| b == b'\t') else {
                bail!(
                    "unexpected `git ls-tree` output: {}",
                    String::from_utf8_lossy(entry)
                );
            };
            let meta = std::str::from_utf8(&entry[..tab_pos])
                .context("unexpected non-UTF-8 `git ls-tree` metadata")?;
            let raw_path = &entry[tab_pos + 1..];
            let Ok(path) = String::from_utf8(raw_path.to_vec()) else {
                non_utf8_paths.push(raw_path.to_vec());
                continue;
            };
            let mut parts = meta.split(' ');
            let (Some(mode), Some(kind)) = (parts.next(), parts.next()) else {
                bail!(
                    "unexpected `git ls-tree` output: {}",
                    String::from_utf8_lossy(entry)
                );
            };
            tree.insert(
                path,
                TreeEntry {
                    mode: mode.to_string(),
                    kind: kind.to_string(),
                },
            );
        }

        // 6. Batch `git check-attr` once for all non-changed tracked files in the repo slice.
        let check_paths: Vec<String> = index_flags
            .iter()
            .filter(|(p, tag)| {
                !changes.contains_key(*p) && !tag.is_ascii_lowercase() && **tag != b'S'
            })
            .map(|(p, _)| p.clone())
            .collect();
        let checked_attrs = if check_paths.is_empty() {
            HashMap::new()
        } else {
            batch_check_attrs(top, check_paths, normalizes_text)?
        };

        Ok(Self {
            top: top.to_path_buf(),
            commit: commit.to_string(),
            changes,
            bad_statuses,
            untracked,
            index_flags,
            normalizes_text,
            tree,
            checked_attrs,
            non_utf8_paths,
        })
    }

    fn has_non_utf8_under(&self, prefix: &str) -> bool {
        if prefix.is_empty() {
            return !self.non_utf8_paths.is_empty();
        }
        let prefix_bytes = prefix.as_bytes();
        self.non_utf8_paths
            .iter()
            .any(|raw| raw.starts_with(prefix_bytes))
    }
}

fn path_in_prefix(path: &str, prefix: &str) -> bool {
    prefix.is_empty() || path.starts_with(prefix)
}

fn batch_check_attrs(
    top: &Path,
    paths: Vec<String>,
    normalizes_text: bool,
) -> Result<HashMap<String, CheckedAttr>> {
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
    let mut out: HashMap<String, CheckedAttr> = HashMap::new();
    for triple in fields.chunks(3) {
        let [path, attribute, value] = triple else {
            continue;
        };
        let active = !matches!(*value, b"unspecified" | b"unset");
        let path_str = std::str::from_utf8(path).context("git printed a non-UTF-8 path")?;
        if active && matches!(*attribute, b"filter" | b"ident") {
            out.insert(
                path_str.to_string(),
                CheckedAttr::FilterOrIdent(String::from_utf8_lossy(attribute).into_owned()),
            );
            continue;
        }
        if active || (*attribute == b"text" && *value == b"unspecified" && normalizes_text) {
            out.entry(path_str.to_string())
                .or_insert(CheckedAttr::Converted);
        }
    }
    Ok(out)
}

/// Analyze incremental test impact for `1..N` target packages sharing `db`:
/// - Runs git diff / ls-files / ls-tree / check-attr / cat-file ONCE per
///   `(repo_top, baseline_commit)` group.
/// - Diffs each unique package (including shared workspace dependencies) ONCE.
/// - Runs Rust Tier 1 + Tier 2 impact ONCE per unique Rust package.
/// - Builds ONE shared [`WorkspaceImpactGraph`] for `current`, and at most ONE
///   shared [`WorkspaceImpactGraph`] for `baseline` per `(repo_top, baseline_commit)`
///   group (only when at least one `.baml` file changed).
pub(crate) fn analyze_workspace(
    db: &ProjectDatabase,
    requests: &[PackageImpactRequest],
) -> Result<WorkspaceImpactResult> {
    if requests.is_empty() {
        return Ok(WorkspaceImpactResult {
            per_package: HashMap::new(),
            per_package_errors: HashMap::new(),
            static_facts: HashMap::new(),
        });
    }

    // Map canonical directory -> SourceRoot across all roots reachable from any target.
    let mut root_by_dir: HashMap<PathBuf, SourceRoot> = HashMap::new();
    for req in requests {
        for &sr in visible_packages(db, req.root) {
            if sr.kind(db) == SourceRootKind::Stdlib {
                continue;
            }
            if let Ok(dir) = dunce_canonical(db.root_directory(sr)) {
                root_by_dir.insert(dir, sr);
            }
        }
    }

    // 1. Resolve `(top, commit)` for each request and group by
    //    `(top, commit, rust_ctx)`. Including `rust_ctx` (whether one was
    //    supplied, its Rust profile, strictness, and target triple) keeps
    //    mixed-profile workspaces isolated so one package's Tier 2 snapshot
    //    never narrows a package whose effective Rust context differs.
    type BaselineGroupKey = (PathBuf, String, Option<RustSinceContext>);
    let mut per_package: HashMap<SourceRoot, Impact> = HashMap::new();
    let mut per_package_errors: HashMap<SourceRoot, anyhow::Error> = HashMap::new();
    let mut resolve_cache: HashMap<(PathBuf, String), (PathBuf, String)> = HashMap::new();
    let mut group_order: Vec<BaselineGroupKey> = Vec::new();
    let mut groups: HashMap<BaselineGroupKey, Vec<usize>> = HashMap::new();

    for (idx, req) in requests.iter().enumerate() {
        let pkg_root = match dunce_canonical(&req.resolved.package.root)
            .with_context(|| format!("could not select the tests changed since `{}`", req.rev))
        {
            Ok(root) => root,
            Err(err) => {
                per_package_errors.insert(req.root, err);
                continue;
            }
        };
        let key = (pkg_root.clone(), req.rev.clone());
        let (top, commit) = if let Some(cached) = resolve_cache.get(&key) {
            cached.clone()
        } else {
            match resolve(&pkg_root, &req.rev)
                .with_context(|| format!("could not select the tests changed since `{}`", req.rev))
            {
                Ok(resolved_git) => {
                    resolve_cache.insert(key, resolved_git.clone());
                    resolved_git
                }
                Err(err) => {
                    per_package_errors.insert(req.root, err);
                    continue;
                }
            }
        };
        let group_key = (top, commit, req.rust_ctx.clone());
        if !groups.contains_key(&group_key) {
            group_order.push(group_key.clone());
        }
        groups.entry(group_key).or_default().push(idx);
    }

    let mut tier2_guards_by_root: HashMap<SourceRoot, Vec<DiscoveryInputGuard>> = HashMap::new();
    struct PendingTarget {
        req_idx: usize,
        group_idx: usize,
        any_baml_changed: bool,
        rust_sources_changed: bool,
        closure_roots: Vec<SourceRoot>,
    }

    struct GroupBaseState {
        top: PathBuf,
        commit: String,
        changed_base_files: HashMap<SourceRoot, BTreeMap<PathBuf, String>>,
        /// Per-baseline-group Rust impact (kept strictly isolated across
        /// distinct `(top, commit, rust_ctx)` groups so different `--since`
        /// baselines or Rust profiles/strictness/VM modes sharing a Rust
        /// dependency never leak Tier 2 narrowing across packages).
        rust_impact: RustImpact,
        target_roots: Vec<SourceRoot>,
    }

    let mut pending_targets: Vec<PendingTarget> = Vec::new();
    let mut group_states: Vec<GroupBaseState> = Vec::new();

    for (group_idx, (top, commit, group_rust_ctx)) in group_order.into_iter().enumerate() {
        let req_indices = &groups[&(top.clone(), commit.clone(), group_rust_ctx.clone())];
        let failed =
            |rev: &str, err: anyhow::Error| format!("could not compare with `{rev}`: {err:#}");

        // Check workspace manifests ONCE per unique workspace path, and verify
        // all dependencies live inside `top`.
        let mut ws_manifest_cache: HashMap<PathBuf, Result<WorkspaceManifestDiff>> = HashMap::new();
        let mut active_req_indices: Vec<usize> = Vec::new();

        for &req_idx in req_indices {
            let req = &requests[req_idx];
            let meta_check = (|| -> Result<Option<(bool, String)>> {
                if let Some(workspace) = &req.resolved.workspace {
                    let ws_root = dunce_canonical(workspace)?;
                    let diff = ws_manifest_cache
                        .entry(ws_root.clone())
                        .or_insert_with(|| diff_workspace_manifest(&ws_root, &top, &commit));
                    match diff {
                        Ok(ws_diff) => {
                            if let Some(hit) =
                                workspace_manifest_affects(&req.resolved, &ws_root, ws_diff)?
                            {
                                return Ok(Some(hit));
                            }
                        }
                        Err(err) => {
                            return Err(anyhow!("{err:#}"));
                        }
                    }
                }
                for dependency in &req.resolved.dependencies {
                    let folder = dunce_canonical(&dependency.root)?;
                    if !folder.starts_with(&top) {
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
            })();

            match meta_check.map_err(|err| failed(&req.rev, err)) {
                Ok(Some((uses_others, reason))) => {
                    per_package.insert(
                        req.root,
                        Impact {
                            rev: req.rev.clone(),
                            selection: all(reason),
                            uses_others,
                            assumptions: req.assumptions.clone(),
                            tier2_guards: Vec::new(),
                        },
                    );
                }
                Err(reason) => {
                    per_package.insert(
                        req.root,
                        Impact {
                            rev: req.rev.clone(),
                            selection: all(reason),
                            uses_others: false,
                            assumptions: req.assumptions.clone(),
                            tier2_guards: Vec::new(),
                        },
                    );
                }
                Ok(None) => active_req_indices.push(req_idx),
            }
        }

        if active_req_indices.is_empty() {
            group_states.push(GroupBaseState {
                top,
                commit,
                changed_base_files: HashMap::new(),
                rust_impact: RustImpact::default(),
                target_roots: Vec::new(),
            });
            continue;
        }

        // Collect all unique packages (canonical dir -> (&ResolvedPackage, SourceRoot))
        // needed by active requests in this `(top, commit)` group.
        let mut unique_pkgs: BTreeMap<PathBuf, (&ResolvedPackage, Option<SourceRoot>)> =
            BTreeMap::new();
        for &req_idx in &active_req_indices {
            let req = &requests[req_idx];
            for pkg in
                std::iter::once(&req.resolved.package).chain(req.resolved.dependencies.iter())
            {
                if let Ok(dir) = dunce_canonical(&pkg.root) {
                    let sr = root_by_dir.get(&dir).copied();
                    unique_pkgs.entry(dir).or_insert((pkg, sr));
                }
            }
        }

        let pkg_rel_paths: Vec<String> = unique_pkgs
            .keys()
            .filter_map(|dir| {
                dir.strip_prefix(&top)
                    .ok()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
            })
            .collect();

        // ONE git pass for this `(top, commit)` group.
        let repo_diff = match RepoDiff::compute(&top, &commit, &pkg_rel_paths) {
            Ok(rd) => rd,
            Err(err) => {
                let msg = format!("{err:#}");
                for &req_idx in &active_req_indices {
                    let req = &requests[req_idx];
                    per_package.insert(
                        req.root,
                        Impact {
                            rev: req.rev.clone(),
                            selection: all(format!("could not compare with `{}`: {msg}", req.rev)),
                            uses_others: false,
                            assumptions: req.assumptions.clone(),
                            tier2_guards: Vec::new(),
                        },
                    );
                }
                group_states.push(GroupBaseState {
                    top,
                    commit,
                    changed_base_files: HashMap::new(),
                    rust_impact: RustImpact::default(),
                    target_roots: Vec::new(),
                });
                continue;
            }
        };

        // Diff each unique package once (using the shared RepoDiff), and collect
        // all ancestor `.gitattributes` and `.baml` blobs needed across the group.
        let sample_rev = requests[active_req_indices[0]].rev.as_str();
        let mut pkg_diffs: HashMap<PathBuf, PackageDiff> = HashMap::new();
        let mut ancestor_attr_cache: HashMap<PathBuf, Option<String>> = HashMap::new();

        for (pkg_root, &(pkg, sr_opt)) in &unique_pkgs {
            let Some(sr) = sr_opt else {
                pkg_diffs.insert(
                    pkg_root.clone(),
                    PackageDiff::Fallback(format!(
                        "the package `{}` could not be matched to a loaded source root",
                        pkg.name
                    )),
                );
                continue;
            };
            let has_rust = crate::rust::has_rust(db, sr).unwrap_or(false);
            let diff = diff_package_with_repo_diff(
                pkg,
                pkg_root,
                has_rust,
                &repo_diff,
                sample_rev,
                &mut ancestor_attr_cache,
            )
            .unwrap_or_else(|err| {
                PackageDiff::Fallback(format!("could not compare with `{sample_rev}`: {err:#}"))
            });
            pkg_diffs.insert(pkg_root.clone(), diff);
        }

        // Run Tier 1 Rust impact ONCE per unique Rust package in this
        // `(top, commit, group_rust_ctx)` group (in parallel via rayon).
        // Tier 1 Cargo discovery is always strictly read-only
        // (`--locked --offline`) so planning never triggers rustup installs,
        // `Cargo.lock` writes, or network fetches.
        let rust_opts = match group_rust_ctx.as_ref() {
            Some(c) => crate::rust::RustOptions {
                locked: true,
                offline: true,
                ..c.rust
            },
            None => crate::rust::RustOptions {
                locked: true,
                offline: true,
                ..Default::default()
            },
        };
        let target_triple = group_rust_ctx
            .as_ref()
            .map_or_else(crate::native_link::host_target_triple, |c| {
                c.target_triple.clone()
            });
        let rust_candidates: Vec<(ProjectDatabase, SourceRoot, PathBuf, PathBuf)> = unique_pkgs
            .iter()
            .filter_map(|(pkg_root, &(_, sr_opt))| {
                let sr = sr_opt?;
                if crate::rust::has_rust(db, sr).unwrap_or(false) {
                    let home = crate::rust::home_of(db, sr);
                    Some((db.clone(), sr, pkg_root.clone(), home.dir))
                } else {
                    None
                }
            })
            .collect();
        let tier1_results: Vec<(SourceRoot, PackageRustImpact, Option<DiscoveryInputGuard>)> =
            rust_candidates
                .into_par_iter()
                .map(|(db_snap, sr, pkg_root, home_dir)| {
                    let (pkg_impact, guard) = tier1_package_impact_with_guard(
                        &db_snap,
                        sr,
                        &pkg_root,
                        &home_dir,
                        &top,
                        &commit,
                        &target_triple,
                        rust_opts,
                    );
                    (sr, pkg_impact, guard)
                })
                .collect();
        let mut group_rust_impact = RustImpact::default();
        // Capture Tier 1 dirtiness BEFORE Tier 2 narrowing so comment-only edits
        // in sibling path crates still invalidate tests with `FsRead`.
        let mut group_tier1_dirty: std::collections::HashSet<SourceRoot> =
            std::collections::HashSet::new();
        for (sr, pkg_impact, guard) in tier1_results {
            if pkg_impact != PackageRustImpact::Clean {
                group_tier1_dirty.insert(sr);
                group_rust_impact.packages.insert(sr, pkg_impact);
            } else if let Some(guard) = guard {
                tier2_guards_by_root.entry(sr).or_default().push(guard);
            }
        }

        // Tier 2 narrowing ONCE for all active targets in this group, strictly
        // using this group's own `RustSinceContext` (and only when write-capable
        // preparation is permitted — never ahead of an earlier immediate runner).
        let group_target_roots: Vec<SourceRoot> = active_req_indices
            .iter()
            .map(|&i| requests[i].root)
            .collect();
        if let Some(ctx) = group_rust_ctx.as_ref()
            && ctx.allow_tier2_build
            && !group_rust_impact.is_empty()
        {
            let guards = narrow_with_tier2_roots(
                db,
                &group_target_roots,
                &top,
                &commit,
                ctx,
                &mut group_rust_impact,
            );
            for (sr, root_guards) in guards {
                tier2_guards_by_root
                    .entry(sr)
                    .or_default()
                    .extend(root_guards);
            }
        }

        let mut changed_base_files: HashMap<SourceRoot, BTreeMap<PathBuf, String>> = HashMap::new();
        for (pkg_root, &(_, sr_opt)) in &unique_pkgs {
            if let Some(sr) = sr_opt
                && let Some(PackageDiff::Analyzed {
                    base_files,
                    baml_changed: true,
                    ..
                }) = pkg_diffs.get(pkg_root)
            {
                changed_base_files.insert(sr, base_files.clone());
            }
        }

        // Classify each active request in this group.
        for &req_idx in &active_req_indices {
            let req = &requests[req_idx];
            let mut fallback_reason: Option<String> = None;
            let mut any_baml_changed = false;
            let mut any_rust_files_changed = false;
            let mut any_rust_impact = false;
            let mut closure_roots = Vec::new();

            for pkg in
                std::iter::once(&req.resolved.package).chain(req.resolved.dependencies.iter())
            {
                let Ok(pkg_root) = dunce_canonical(&pkg.root) else {
                    fallback_reason = Some(format!(
                        "could not resolve package `{}`",
                        pkg.root.display()
                    ));
                    break;
                };
                if let Some(&sr) = root_by_dir.get(&pkg_root) {
                    closure_roots.push(sr);
                    if group_tier1_dirty.contains(&sr)
                        || group_rust_impact
                            .packages
                            .get(&sr)
                            .is_some_and(|imp| *imp != PackageRustImpact::Clean)
                    {
                        any_rust_impact = true;
                    }
                }
                match pkg_diffs.get(&pkg_root) {
                    Some(PackageDiff::Fallback(reason)) => {
                        fallback_reason = Some(reason.clone());
                        break;
                    }
                    Some(PackageDiff::Analyzed {
                        baml_changed,
                        rust_files_changed,
                        ..
                    }) => {
                        any_baml_changed |= *baml_changed;
                        any_rust_files_changed |= *rust_files_changed;
                    }
                    None => {
                        fallback_reason =
                            Some(format!("the package `{}` could not be diffed", pkg.name));
                        break;
                    }
                }
            }

            if let Some(reason) = fallback_reason {
                per_package.insert(
                    req.root,
                    Impact {
                        rev: req.rev.clone(),
                        selection: all(reason),
                        uses_others: false,
                        assumptions: req.assumptions.clone(),
                        tier2_guards: Vec::new(),
                    },
                );
            } else {
                pending_targets.push(PendingTarget {
                    req_idx,
                    group_idx,
                    any_baml_changed,
                    rust_sources_changed: any_rust_files_changed || any_rust_impact,
                    closure_roots,
                });
            }
        }

        group_states.push(GroupBaseState {
            top,
            commit,
            changed_base_files,
            rust_impact: group_rust_impact,
            target_roots: group_target_roots,
        });
    }

    // 2. Build ONE clean `WorkspaceImpactGraph` for `current` across ALL requests
    //    (gives exact `StaticTestFacts`, serves all Rust-clean groups, and serves
    //    as `base_snap` for Rust-only changes). For any baseline group with
    //    non-empty `rust_impact`, build a group-isolated salted `WorkspaceImpactGraph`
    //    so distinct `--since` baselines sharing a Rust dependency never overwrite
    //    each other's dirty items.
    baml_db::prime_inference_parallel(db);
    let all_target_roots: Vec<SourceRoot> = requests.iter().map(|r| r.root).collect();
    let clean_head_graph =
        WorkspaceImpactGraph::build(db, &all_target_roots, &RustImpact::default());
    let mut static_facts: HashMap<SourceRoot, StaticTestFacts> = HashMap::new();
    for &sr in &all_target_roots {
        static_facts.insert(sr, clean_head_graph.static_facts(sr));
    }

    let group_head_graphs: Vec<Option<WorkspaceImpactGraph>> = group_states
        .iter()
        .map(|state| {
            (!state.rust_impact.is_empty() && !state.target_roots.is_empty())
                .then(|| WorkspaceImpactGraph::build(db, &state.target_roots, &state.rust_impact))
        })
        .collect();
    let head_graph_for = |group_idx: usize| -> &WorkspaceImpactGraph {
        group_head_graphs[group_idx]
            .as_ref()
            .unwrap_or(&clean_head_graph)
    };

    // 3. Fast path: targets with NO BAML changes.
    let mut baml_changed_by_group: HashMap<usize, Vec<usize>> = HashMap::new();
    for (p_idx, target) in pending_targets.iter().enumerate() {
        let req = &requests[target.req_idx];
        if !target.any_baml_changed {
            let mut head_snap = head_graph_for(target.group_idx).snapshot_for(req.root);
            let selection = if !target.rust_sources_changed {
                baml_test_impact::select(&head_snap, &head_snap, &req.assumptions)
            } else {
                let base_snap = clean_head_graph.snapshot_for(req.root);
                if head_snap.sources == base_snap.sources {
                    head_snap.sources =
                        baml_test_impact::Fingerprint(head_snap.sources.0.wrapping_add(1));
                }
                baml_test_impact::select(&base_snap, &head_snap, &req.assumptions)
            };
            let uses_others = matches!(&selection, Selection::All { reasons }
                if reasons.iter().all(|reason| reason == USES_OTHER_PACKAGES));
            let tier2_guards = target
                .closure_roots
                .iter()
                .filter_map(|sr| tier2_guards_by_root.get(sr))
                .flatten()
                .cloned()
                .collect();
            per_package.insert(
                req.root,
                Impact {
                    rev: req.rev.clone(),
                    selection,
                    uses_others,
                    assumptions: req.assumptions.clone(),
                    tier2_guards,
                },
            );
        } else {
            baml_changed_by_group
                .entry(target.group_idx)
                .or_default()
                .push(p_idx);
        }
    }

    // 4. Build AT MOST ONE `base_db` + `base_graph` per `(top, commit)` group
    //    that has BAML-changed targets.
    for (group_idx, p_indices) in baml_changed_by_group {
        let state = &group_states[group_idx];
        let _ = (&state.top, &state.commit);
        let group_projects: Vec<ResolvedProject> = p_indices
            .iter()
            .map(|&p| requests[pending_targets[p].req_idx].resolved.clone())
            .collect();
        let (mut base_db, base_target_roots) = match build_db_from_packages(&group_projects) {
            Ok(built) => built,
            Err(err) => {
                for &p_idx in &p_indices {
                    let req = &requests[pending_targets[p_idx].req_idx];
                    per_package.insert(
                        req.root,
                        Impact {
                            rev: req.rev.clone(),
                            selection: all(format!(
                                "could not compare with `{}`: {err:#}",
                                req.rev
                            )),
                            uses_others: false,
                            assumptions: req.assumptions.clone(),
                            tier2_guards: Vec::new(),
                        },
                    );
                }
                continue;
            }
        };

        // Map canonical dir -> base SourceRoot in `base_db`.
        let mut base_root_by_dir: HashMap<PathBuf, SourceRoot> = HashMap::new();
        for &base_sr in &base_target_roots {
            for &sr in visible_packages(&base_db, base_sr) {
                if sr.kind(&base_db) == SourceRootKind::Stdlib {
                    continue;
                }
                if let Ok(dir) = dunce_canonical(base_db.root_directory(sr)) {
                    base_root_by_dir.insert(dir, sr);
                }
            }
        }

        // Apply base files for each changed SourceRoot; record any per-root load
        // failures so one bad package does not poison unrelated targets.
        let mut invalid_base_roots: HashMap<SourceRoot, String> = HashMap::new();
        for (&head_sr, base_files) in &state.changed_base_files {
            if let Ok(dir) = dunce_canonical(db.root_directory(head_sr))
                && let Some(&base_sr) = base_root_by_dir.get(&dir)
                && let Err(invalid) = base_db.set_root_files(
                    base_sr,
                    base_files
                        .iter()
                        .map(|(path, text)| (path.as_path(), text.as_str())),
                )
            {
                invalid_base_roots.insert(head_sr, invalid.to_string());
            }
        }

        baml_db::prime_inference_parallel(&base_db);

        // Validate compilation per target root so one broken baseline package
        // does not poison unrelated workspace targets.
        let mut compilable: Vec<(usize, SourceRoot)> = Vec::new();
        for (&p_idx, &base_sr) in p_indices.iter().zip(&base_target_roots) {
            let target = &pending_targets[p_idx];
            let req = &requests[target.req_idx];
            if let Some(err) = target
                .closure_roots
                .iter()
                .find_map(|sr| invalid_base_roots.get(sr))
            {
                per_package.insert(
                    req.root,
                    Impact {
                        rev: req.rev.clone(),
                        selection: all(format!("{err} at `{}`", req.rev)),
                        uses_others: false,
                        assumptions: req.assumptions.clone(),
                        tier2_guards: Vec::new(),
                    },
                );
                continue;
            }
            if baml_db::CheckedWorld::collect(&base_db, base_sr).is_err() {
                per_package.insert(
                    req.root,
                    Impact {
                        rev: req.rev.clone(),
                        selection: all(format!("the project does not compile at `{}`", req.rev)),
                        uses_others: false,
                        assumptions: req.assumptions.clone(),
                        tier2_guards: Vec::new(),
                    },
                );
                continue;
            }
            compilable.push((p_idx, base_sr));
        }

        if compilable.is_empty() {
            continue;
        }
        let valid_base_roots: Vec<SourceRoot> = compilable.iter().map(|&(_, sr)| sr).collect();
        let base_graph =
            WorkspaceImpactGraph::build(&base_db, &valid_base_roots, &RustImpact::default());

        for (p_idx, base_sr) in compilable {
            let target = &pending_targets[p_idx];
            let req = &requests[target.req_idx];
            let base_snap = base_graph.snapshot_for(base_sr);
            let mut head_snap = head_graph_for(target.group_idx).snapshot_for(req.root);
            if target.rust_sources_changed && head_snap.sources == base_snap.sources {
                head_snap.sources =
                    baml_test_impact::Fingerprint(head_snap.sources.0.wrapping_add(1));
            }
            let selection = baml_test_impact::select(&base_snap, &head_snap, &req.assumptions);
            let uses_others = matches!(&selection, Selection::All { reasons }
                if reasons.iter().all(|reason| reason == USES_OTHER_PACKAGES));
            let tier2_guards = target
                .closure_roots
                .iter()
                .filter_map(|sr| tier2_guards_by_root.get(sr))
                .flatten()
                .cloned()
                .collect();
            per_package.insert(
                req.root,
                Impact {
                    rev: req.rev.clone(),
                    selection,
                    uses_others,
                    assumptions: req.assumptions.clone(),
                    tier2_guards,
                },
            );
        }
    }

    Ok(WorkspaceImpactResult {
        per_package,
        per_package_errors,
        static_facts,
    })
}

/// Diff one package against `repo_diff` without re-running `git diff`,
/// `git ls-files`, `git ls-tree`, or `git check-attr`.
fn diff_package_with_repo_diff(
    pkg: &ResolvedPackage,
    root: &Path,
    has_rust: bool,
    repo_diff: &RepoDiff,
    rev: &str,
    ancestor_attr_cache: &mut HashMap<PathBuf, Option<String>>,
) -> Result<PackageDiff> {
    let top = &repo_diff.top;
    let commit = &repo_diff.commit;
    let head: BTreeMap<PathBuf, &str> = pkg
        .files
        .iter()
        .map(|(path, text)| Ok((dunce_canonical(path)?, text.as_str())))
        .collect::<Result<_>>()?;

    let project = root
        .strip_prefix(top)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let prefix = if project.is_empty() {
        String::new()
    } else {
        format!("{project}/")
    };

    if repo_diff.has_non_utf8_under(&prefix) {
        return Ok(PackageDiff::Fallback(format!(
            "git printed a non-UTF-8 path under `{}`",
            if prefix.is_empty() {
                "."
            } else {
                prefix.trim_end_matches('/')
            }
        )));
    }

    if let Some((path, status)) = repo_diff
        .bad_statuses
        .iter()
        .find(|(p, _)| path_in_prefix(p, &prefix))
    {
        return Ok(PackageDiff::Fallback(format!(
            "`{path}` has status `{status}` in `git diff`"
        )));
    }

    let mut changes: BTreeMap<String, Change> = repo_diff
        .changes
        .iter()
        .filter(|(p, _)| path_in_prefix(p, &prefix))
        .map(|(p, c)| (p.clone(), *c))
        .collect();
    for path in &repo_diff.untracked {
        if !path_in_prefix(path, &prefix) {
            continue;
        }
        let absolute = top.join(path);
        if is_cli_output(root, &absolute) {
            continue;
        }
        changes.insert(path.clone(), Change::Added);
    }

    let source_dir = baml_db::project_source_root(root);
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
        if has_rust && is_rust_managed_file(root, &absolute) {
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

    let ancestor_reason = if let Some(cached) = ancestor_attr_cache.get(root) {
        cached.clone()
    } else {
        let computed = changed_ancestor_attributes(root, top, commit)?;
        ancestor_attr_cache.insert(root.to_path_buf(), computed.clone());
        computed
    };
    if let Some(reason) = ancestor_reason {
        return Ok(PackageDiff::Fallback(reason));
    }

    // Hidden edits check using the already-computed `repo_diff.index_flags`
    // and `repo_diff.checked_attrs`.
    for (path, &tag) in &repo_diff.index_flags {
        if !path_in_prefix(path, &prefix) {
            continue;
        }
        let absolute = top.join(path);
        if head.contains_key(&absolute) || changes.contains_key(path) {
            continue;
        }
        if tag.is_ascii_lowercase() || tag == b'S' {
            return Ok(PackageDiff::Fallback(format!(
                "`{path}` is marked assume-unchanged or skip-worktree, so git does not report its edits"
            )));
        }
        match repo_diff.checked_attrs.get(path) {
            Some(CheckedAttr::FilterOrIdent(attr)) => {
                return Ok(PackageDiff::Fallback(format!(
                    "`{path}` has the git attribute `{attr}`, so git compares converted content"
                )));
            }
            Some(CheckedAttr::Converted) if !matches_base_checkout(top, commit, path)? => {
                return Ok(PackageDiff::Fallback(format!(
                    "`{path}` differs byte for byte despite Git's text conversion"
                )));
            }
            Some(CheckedAttr::Converted) | None => {}
        }
    }

    // Tree slice for this package.
    if let Some((path, _)) = repo_diff
        .tree
        .iter()
        .find(|(p, entry)| path_in_prefix(p, &prefix) && entry.mode == "160000")
    {
        return Ok(PackageDiff::Fallback(format!(
            "`{path}` is a submodule, whose changes git does not fully report"
        )));
    }
    let source_prefix = format!("{prefix}{}/", baml_db::BAML_SRC_DIR);
    if !repo_diff
        .tree
        .keys()
        .any(|path| path.starts_with(&source_prefix))
    {
        return Ok(PackageDiff::Fallback(format!(
            "`{}/` does not exist at `{rev}`",
            baml_db::BAML_SRC_DIR
        )));
    }

    let added: BTreeSet<&str> = changes
        .iter()
        .filter(|(_, change)| **change == Change::Added)
        .map(|(path, _)| path.as_str())
        .collect();
    let mut base: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut baml_changed = false;
    let mut wanted: Vec<(PathBuf, String, Option<&str>)> = Vec::new();
    for (absolute, text) in &head {
        let Ok(rel) = absolute.strip_prefix(top) else {
            return Ok(PackageDiff::Fallback(format!(
                "`{}` is loaded from outside the repository",
                absolute.display()
            )));
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        match repo_diff.tree.get(&rel) {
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
    for (rel, entry) in &repo_diff.tree {
        if rel.ends_with(".baml") && rel.starts_with(&source_prefix) && entry.kind == "blob" {
            let absolute = top.join(rel);
            if std::fs::symlink_metadata(&absolute).is_err() {
                wanted.push((absolute, rel.clone(), None));
            }
        }
    }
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

enum WorkspaceManifestDiff {
    Unchanged,
    AllPackages(String),
    DependenciesChanged {
        rel: String,
        changed_keys: BTreeSet<String>,
    },
}

fn diff_workspace_manifest(
    workspace_root: &Path,
    top: &Path,
    commit: &str,
) -> Result<WorkspaceManifestDiff> {
    let manifest = workspace_root.join(baml_db::BAML_WORKSPACE_TOML);
    let Ok(rel) = manifest.strip_prefix(top) else {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`{}` is outside the repository",
            baml_db::BAML_WORKSPACE_TOML
        )));
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    if rel.contains('\n') {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`{}` has a newline in its name",
            rel.escape_debug()
        )));
    }
    let head_bytes = match std::fs::symlink_metadata(&manifest) {
        Ok(meta) if meta.is_file() => std::fs::read(&manifest)?,
        _ => {
            return Ok(WorkspaceManifestDiff::AllPackages(format!(
                "`{rel}` is not a regular file"
            )));
        }
    };
    let base_bytes = git_blobs(top, commit, std::iter::once(rel.as_str()))?
        .into_iter()
        .next()
        .flatten();
    let Some(base_bytes) = base_bytes else {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`{rel}` did not exist at the base commit"
        )));
    };
    if head_bytes == base_bytes {
        return Ok(WorkspaceManifestDiff::Unchanged);
    }
    let (Ok(base_text), Ok(head_text)) = (
        std::str::from_utf8(&base_bytes),
        std::str::from_utf8(&head_bytes),
    ) else {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`{rel}` is not valid UTF-8"
        )));
    };
    let (Ok(base), Ok(head)) = (
        baml_db::manifest::parse_workspace(base_text),
        baml_db::manifest::parse_workspace(head_text),
    ) else {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`{rel}` changed and could not be parsed at both revisions"
        )));
    };
    if base.toolchain != head.toolchain {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`[toolchain]` changed in `{rel}`"
        )));
    }
    if base.rust != head.rust {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`[rust]` changed in `{rel}`"
        )));
    }
    if base.unknown != head.unknown {
        return Ok(WorkspaceManifestDiff::AllPackages(format!(
            "`{rel}` changed outside `[dependencies]`"
        )));
    }
    let changed_keys: BTreeSet<String> = base
        .dependencies
        .keys()
        .chain(head.dependencies.keys())
        .filter(|key| {
            match (
                base.dependencies.get(key.as_str()),
                head.dependencies.get(key.as_str()),
            ) {
                (Some(a), Some(b)) => !dependency_spec_equal(a, b),
                _ => true,
            }
        })
        .cloned()
        .collect();
    if changed_keys.is_empty() {
        return Ok(WorkspaceManifestDiff::Unchanged);
    }
    Ok(WorkspaceManifestDiff::DependenciesChanged { rel, changed_keys })
}

fn workspace_manifest_affects(
    resolved: &ResolvedProject,
    workspace_root: &Path,
    diff: &WorkspaceManifestDiff,
) -> Result<Option<(bool, String)>> {
    match diff {
        WorkspaceManifestDiff::Unchanged => Ok(None),
        WorkspaceManifestDiff::AllPackages(reason) => Ok(Some((false, reason.clone()))),
        WorkspaceManifestDiff::DependenciesChanged { rel, changed_keys } => {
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
