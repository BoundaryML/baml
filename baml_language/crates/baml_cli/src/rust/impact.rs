//! Tier 1 (Cargo input closure) and Tier 2 (compiled symbol-closure diff)
//! incremental impact analysis for BAML packages with Rust code.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::Result;
use baml_bcu::{mangle_package_id, mangle_rust_free_fn, mangle_rust_method};
use baml_db::{
    ProjectDatabase, SourceRoot, SourceRootKind,
    baml_compiler2_hir::{
        body::{FunctionBody, function_body},
        file_package::file_package,
        item_data::{MethodOwner, class_data, file_functions, function_data, method_owner},
        loc::FunctionLoc,
        package::visible_packages,
    },
    baml_compiler2_hir_ty::package_interface::rust_interface_digest,
    outside_suffix,
};
use baml_test_impact::{PackageRustImpact, RustImpact};
use serde::{Deserialize, Serialize};

use super::{
    CARGO_LOCK, CARGO_TOML, RustDirs, RustOptions,
    build::build_program,
    cargo::Cargo,
    outside::Home,
    project::{self, RustPackage, home_of, sync_all},
    real_path, resolve_profile,
    symbol_hash::{self, PackageSymbolHashes},
};
use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    native_link::{ExtraLinkInputs, NativeOutputKind},
    reporter::Reporter,
};

/// Context passed into `since` analysis when a native run can perform Tier 2
/// compiled symbol-closure diffing.
#[derive(Debug, Clone)]
pub(crate) struct RustSinceContext {
    pub(crate) rust: RustOptions,
    pub(crate) target_triple: String,
}

/// Whether `abs_path` inside `pkg_root` is a Rust-owned input file (handled by
/// Tier 1 / Tier 2 Rust impact rather than causing an immediate non-`.baml`
/// fallback).
pub(crate) fn is_rust_managed_file(pkg_root: &Path, abs_path: &Path) -> bool {
    let Ok(rel) = abs_path.strip_prefix(pkg_root) else {
        return false;
    };
    if rel
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
    {
        return true;
    }
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    matches!(
        rel_str.as_str(),
        "Cargo.toml" | "Cargo.lock" | "build.rs" | "rust-toolchain.toml" | "rust-toolchain"
    ) || rel_str.starts_with(".cargo/")
}

/// Compute the deterministic `(baml_item_path, c_symbol_name)` connector list
/// for every user-defined `rust function` and `rust class` method in `root`.
pub(crate) fn package_connectors(
    db: &ProjectDatabase,
    root: SourceRoot,
    home_dir: &Path,
) -> Vec<(String, String)> {
    let symbol_id = mangle_package_id(
        None,
        &rust_interface_digest(db, root),
        outside_suffix(db, home_dir, root).as_deref(),
    );
    let mut out = Vec::new();
    for &file in root.files(db) {
        let namespace = file_package(db, file).namespace_path;
        let ns_strs: Vec<&str> = namespace.iter().map(|n| n.as_str()).collect();
        for &func in file_functions(db, file) {
            if !is_user_rust_function(db, func) {
                continue;
            }
            let fn_name = function_data(db, func).name.as_str();
            let (item_path, symbol) = match method_owner(db, func) {
                None => {
                    let path = std::iter::once("root")
                        .chain(ns_strs.iter().copied())
                        .chain(std::iter::once(fn_name))
                        .collect::<Vec<_>>()
                        .join(".");
                    (path, mangle_rust_free_fn(&symbol_id, &ns_strs, fn_name))
                }
                Some(MethodOwner::Class(class)) => {
                    let cls = class_data(db, class).name.as_str();
                    let path = std::iter::once("root")
                        .chain(ns_strs.iter().copied())
                        .chain(std::iter::once(cls))
                        .chain(std::iter::once(fn_name))
                        .collect::<Vec<_>>()
                        .join(".");
                    (path, mangle_rust_method(&symbol_id, &ns_strs, cls, fn_name))
                }
                Some(MethodOwner::Interface(_) | MethodOwner::Impl(_)) => continue,
            };
            out.push((item_path, symbol));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn is_user_rust_function(db: &ProjectDatabase, func: FunctionLoc<'_>) -> bool {
    func.file(db).source_root(db).kind(db) != SourceRootKind::Stdlib
        && matches!(function_body(db, func).as_ref(), FunctionBody::Builtin(_))
}

/// Tier 1 exact Cargo input closure check for one BAML package against
/// `base_commit`.
///
/// Returns [`PackageRustImpact::Clean`] when no Rust input in this package's
/// Cargo closure changed since `base_commit`, or [`PackageRustImpact::DirtyAll`]
/// when any input changed (or could not be verified).
#[allow(clippy::too_many_arguments)]
pub(crate) fn tier1_package_impact(
    db: &ProjectDatabase,
    root: SourceRoot,
    pkg_root: &Path,
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    target_triple: &str,
    rust_options: RustOptions,
) -> PackageRustImpact {
    // 0ms fast path for pure-BAML packages.
    match project::has_rust(db, root) {
        Ok(false) => return PackageRustImpact::Clean,
        Ok(true) => {}
        Err(_) => return PackageRustImpact::DirtyAll,
    }

    let pkg_root = real_path(pkg_root);
    let home_dir = real_path(home_dir);
    let home = Home::new(home_dir.clone());
    let Ok(profile) = resolve_profile(&home, rust_options.rust_profile) else {
        return PackageRustImpact::DirtyAll;
    };
    let target_dir = RustDirs::of(&home_dir).target();
    let profile_name = cargo_profile_dir_name(profile);
    let profile_dir = target_dir.join(target_triple).join(profile_name);
    let host_profile_dir = target_dir.join(profile_name);

    // 1. Check home-level Cargo workspace / toolchain / config files.
    if home_cargo_config_changed(&home_dir, top, base_commit).unwrap_or(true) {
        return PackageRustImpact::DirtyAll;
    }

    // 2. Discover exact local path crates + transitive external crate names via
    //    `cargo metadata`. If unavailable, conservatively return `DirtyAll`
    //    rather than guessing without the full sibling-path closure.
    let manifest_path = pkg_root.join(CARGO_TOML);
    let Some(closure) = (if manifest_path.is_file() {
        read_cargo_closure(&manifest_path, &home_dir, rust_options)
    } else {
        None
    }) else {
        return PackageRustImpact::DirtyAll;
    };

    // Check local path crates (both `pkg_root` and any sibling path crates).
    for local_dir in &closure.local_dirs {
        let Ok(dir) = dunce::canonicalize(local_dir) else {
            return PackageRustImpact::DirtyAll;
        };
        if !dir.starts_with(top) {
            return PackageRustImpact::DirtyAll;
        }
        let is_pkg = dir == pkg_root;
        if local_crate_dir_changed(&dir, &home_dir, top, base_commit, is_pkg, false).unwrap_or(true)
        {
            return PackageRustImpact::DirtyAll;
        }
    }

    // Check `Cargo.lock` scoped to this package's dependency closure (both
    // local and external packages so a local package's lockfile dependency
    // edge changing between two coexisting versions is also detected).
    if !closure.lockfile_packages.is_empty()
        && scoped_cargo_lock_changed(&home_dir, top, base_commit, &closure.lockfile_packages)
            .unwrap_or(true)
    {
        return PackageRustImpact::DirtyAll;
    }

    // Check Cargo build-script (`build.rs`) `rerun-if-changed` /
    // `rerun-if-env-changed` outputs first so we also know which `rustc-env`
    // variables each verified-clean build script sets for its crate, then check
    // `.d` dep-info files in the active target/profile directory for
    // `include_str!` / `include_bytes!` and `# env-dep:` inputs. If either
    // inventory is missing or unreadable, stay dirty.
    let Some(build_script_envs) = inspect_build_script_external_inputs(
        &home_dir,
        &profile_dir,
        &host_profile_dir,
        top,
        base_commit,
        &closure.local_build_scripts,
    )
    .ok()
    .flatten() else {
        return PackageRustImpact::DirtyAll;
    };
    if dep_info_external_inputs_changed_with_envs(
        &home_dir,
        &profile_dir,
        &host_profile_dir,
        top,
        base_commit,
        &closure.local_crate_names,
        &build_script_envs,
    )
    .unwrap_or(true)
    {
        return PackageRustImpact::DirtyAll;
    }

    PackageRustImpact::Clean
}

/// Attempt to narrow any [`PackageRustImpact::DirtyAll`] packages in `impact`
/// using Tier 2 compiled symbol-closure hashing against the cached snapshot for
/// `base_commit`.
///
/// Silently preserves Tier 1 [`PackageRustImpact::DirtyAll`] if no baseline
/// snapshot exists or compilation fails.
pub(crate) fn narrow_with_tier2(
    db: &ProjectDatabase,
    root: SourceRoot,
    top: &Path,
    base_commit: &str,
    ctx: &RustSinceContext,
    impact: &mut RustImpact,
) {
    let dirty_roots: Vec<SourceRoot> = impact
        .packages
        .iter()
        .filter_map(|(&sr, pkg_impact)| {
            matches!(pkg_impact, PackageRustImpact::DirtyAll).then_some(sr)
        })
        .collect();
    if dirty_roots.is_empty() {
        return;
    }

    let home = home_of(db, root);
    let Ok(profile) = resolve_profile(&home, ctx.rust.rust_profile) else {
        return;
    };
    let Some(base_snap) = symbol_hash::load_snapshot(
        &home.dir,
        &ctx.target_triple,
        profile.as_str(),
        ctx.rust.strict,
        base_commit,
    ) else {
        return;
    };

    struct Tier2Candidate {
        root: SourceRoot,
        pkg_key: String,
        connectors: Vec<(String, String)>,
    }

    // Map each dirty SourceRoot to its repo-relative key and check if baseline
    // hashes exist for at least one of them.
    let mut candidates: Vec<Tier2Candidate> = Vec::new();
    for sr in dirty_roots {
        let Ok(pkg_dir) = dunce::canonicalize(db.root_directory(sr)) else {
            continue;
        };
        let Some(pkg_key) = repo_rel_key(top, &pkg_dir) else {
            continue;
        };
        if !base_snap.packages.contains_key(&pkg_key) {
            continue;
        }
        let connectors = package_connectors(db, sr, &home.dir);
        if connectors.is_empty() {
            continue;
        }
        candidates.push(Tier2Candidate {
            root: sr,
            pkg_key,
            connectors,
        });
    }
    if candidates.is_empty() {
        return;
    }

    // Sync & compile ONLY the dirty candidate packages (which already appear in
    // `base_snap.packages`, meaning the baseline native test runner linked them)
    // and their Rust dependency closure, never unrelated workspace packages or
    // build scripts outside the candidate closure.
    let candidate_roots: Vec<SourceRoot> = candidates.iter().map(|c| c.root).collect();
    let candidate_dirs: HashSet<PathBuf> = candidates
        .iter()
        .filter_map(|c| dunce::canonicalize(db.root_directory(c.root)).ok())
        .collect();
    let Ok(all_packages) = sync_all(db, &candidate_roots, &home) else {
        return;
    };
    let direct_packages: Vec<RustPackage> = all_packages
        .iter()
        .filter(|pkg| {
            dunce::canonicalize(&pkg.dir)
                .ok()
                .is_some_and(|d| candidate_dirs.contains(&d))
        })
        .cloned()
        .collect();
    if direct_packages.is_empty() {
        return;
    }
    let quiet_reporter = Reporter::new();
    let build_cfg = NativeBuildConfig {
        target_triple: &ctx.target_triple,
        profile: NativeBuildProfile::Dev,
        opt_level: baml_bcu::mir::OptLevel::Zero,
        runtime_lib: None,
        std_lib_dir: None,
        rust: ctx.rust,
        reporter: &quiet_reporter,
    };
    let Ok(built) = build_program(
        &direct_packages,
        &all_packages,
        &home,
        NativeOutputKind::Executable,
        &build_cfg,
    ) else {
        return;
    };
    // When workspace-wide Cargo feature sharing is disabled and multiple Rust
    // packages exist, compiling only `&direct_packages` here can unify a
    // different dependency feature set than the full native test runner. Leave
    // Tier 1 `DirtyAll` intact rather than narrowing against a potentially
    // different feature configuration.
    if !built.shared_features && (base_snap.packages.len() > 1 || all_packages.len() > 1) {
        return;
    }
    let Some(archive_path) = built.link.archives.first() else {
        return;
    };
    let Ok(link_fingerprint) =
        symbol_hash::compute_link_fingerprint(&built.link, &built.linked_libs)
    else {
        return;
    };

    for Tier2Candidate {
        root: sr,
        pkg_key,
        connectors,
    } in candidates
    {
        let Some(base_pkg) = base_snap.packages.get(&pkg_key) else {
            continue;
        };
        let Ok(head_pkg) =
            symbol_hash::hash_staticlib_connectors(archive_path, &built.program_name, &connectors)
        else {
            continue;
        };
        let head_pkg = head_pkg.with_build_context(built.shared_features, link_fingerprint.clone());
        let narrowed = symbol_hash::diff_package_hashes(base_pkg, &head_pkg);
        impact.packages.insert(sr, narrowed);
    }
}

/// Best-effort persistence of Tier 2 symbol-closure hashes after a native Rust
/// staticlib build completes. Only records packages whose Rust inputs are clean
/// relative to git `HEAD`, so uncommitted edits never pollute `HEAD`'s cache.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_clean_symbol_hashes(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &Home,
    packages: &[RustPackage],
    archive_path: &Path,
    link: &ExtraLinkInputs,
    linked_libs: &[String],
    program_name: &str,
    shared_features: bool,
    target_triple: &str,
    rust_options: RustOptions,
) {
    if packages.is_empty() || !archive_path.is_file() {
        return;
    }
    let Some((top, head_commit)) = resolve_git_head(&home.dir) else {
        return;
    };
    let Ok(profile) = resolve_profile(home, rust_options.rust_profile) else {
        return;
    };
    let Ok(link_fingerprint) = symbol_hash::compute_link_fingerprint(link, linked_libs) else {
        return;
    };

    // Index visible SourceRoots by canonical directory.
    let mut root_by_dir: HashMap<PathBuf, SourceRoot> = HashMap::new();
    for &sr in visible_packages(db, root) {
        if sr.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        if let Ok(dir) = dunce::canonicalize(db.root_directory(sr)) {
            root_by_dir.insert(dir, sr);
        }
    }

    let mut clean_hashes: BTreeMap<String, PackageSymbolHashes> = BTreeMap::new();
    for pkg in packages {
        let Ok(pkg_dir) = dunce::canonicalize(&pkg.dir) else {
            continue;
        };
        let Some(&sr) = root_by_dir.get(&pkg_dir) else {
            continue;
        };
        let Some(pkg_key) = repo_rel_key(&top, &pkg_dir) else {
            continue;
        };
        // Only cache clean HEAD hashes.
        if tier1_package_impact(
            db,
            sr,
            &pkg_dir,
            &home.dir,
            &top,
            &head_commit,
            target_triple,
            rust_options,
        ) != PackageRustImpact::Clean
        {
            continue;
        }
        let connectors = package_connectors(db, sr, &home.dir);
        if connectors.is_empty() {
            continue;
        }
        if let Ok(hashed) =
            symbol_hash::hash_staticlib_connectors(archive_path, program_name, &connectors)
        {
            clean_hashes.insert(
                pkg_key,
                hashed.with_build_context(shared_features, link_fingerprint.clone()),
            );
        }
    }

    let _ = symbol_hash::save_snapshot(
        &home.dir,
        target_triple,
        profile.as_str(),
        rust_options.strict,
        &head_commit,
        clean_hashes,
    );
}

// ── Cargo metadata & closure helpers ─────────────────────────────────────────

struct CargoClosure {
    local_dirs: BTreeSet<PathBuf>,
    local_crate_names: BTreeSet<String>,
    /// Local user crates that declare a `custom-build` (`build.rs`) target:
    /// `(package_name, target_crate_names, canonical_manifest_dir)`.
    local_build_scripts: Vec<(String, Vec<String>, PathBuf)>,
    /// All Cargo package names (both local user packages and external crates)
    /// in this package's dependency closure, used to scope `Cargo.lock` diffs.
    lockfile_packages: BTreeSet<String>,
}

#[derive(Deserialize)]
struct CargoMetadata {
    packages: Vec<CargoPackage>,
    resolve: Option<CargoResolve>,
}

#[derive(Deserialize)]
struct CargoPackage {
    id: String,
    name: String,
    source: Option<String>,
    manifest_path: PathBuf,
    #[serde(default)]
    targets: Vec<CargoTarget>,
}

#[derive(Deserialize)]
struct CargoTarget {
    name: String,
    #[serde(default)]
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct CargoResolve {
    nodes: Vec<CargoResolveNode>,
}

#[derive(Deserialize)]
struct CargoResolveNode {
    id: String,
    dependencies: Vec<String>,
}

fn read_cargo_closure(
    manifest_path: &Path,
    home_dir: &Path,
    rust_options: RustOptions,
) -> Option<CargoClosure> {
    // When `locked` is set (including all VM-mode discovery), keep Cargo
    // discovery strictly read-only (`offline: true`, `--locked --offline`):
    // never install toolchains via rustup, never mutate `Cargo.lock`, and
    // never hit the network.
    let find_opts = if rust_options.locked {
        RustOptions {
            offline: true,
            ..rust_options
        }
    } else {
        rust_options
    };
    let cargo = Cargo::find(find_opts).ok()?;
    let run_meta = |extra: &[&str]| {
        let mut cmd = cargo.command(home_dir);
        cmd.args(["metadata", "--format-version", "1", "--manifest-path"])
            .arg(manifest_path)
            .args(extra);
        cmd.output().ok()
    };
    let output = run_meta(&["--locked", "--offline"]).filter(|o| o.status.success());
    let output = match output {
        Some(o) => o,
        // With `--locked` (including VM mode), do not drop `--locked` or `--offline`.
        None if rust_options.locked => return None,
        // With `--offline`, retry without `--locked` while keeping `--offline`
        // so Cargo never attempts network fetches.
        None if rust_options.offline => run_meta(&["--offline"]).filter(|o| o.status.success())?,
        None => run_meta(&["--offline"])
            .filter(|o| o.status.success())
            .or_else(|| run_meta(&[]).filter(|o| o.status.success()))?,
    };

    let meta: CargoMetadata = serde_json::from_slice(&output.stdout).ok()?;
    let resolve = meta.resolve?;
    let pkg_by_id: HashMap<&str, &CargoPackage> =
        meta.packages.iter().map(|p| (p.id.as_str(), p)).collect();
    let deps_by_id: HashMap<&str, &[String]> = resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.dependencies.as_slice()))
        .collect();

    let canonical_manifest = dunce::canonicalize(manifest_path).ok()?;
    let root_pkg = meta.packages.iter().find(|p| {
        dunce::canonicalize(&p.manifest_path)
            .ok()
            .is_some_and(|m| m == canonical_manifest)
    })?;

    let generated_dir = dunce::canonicalize(RustDirs::of(home_dir).generated()).ok();
    let sdk_dir = super::sdk::resolve_rust_sdk()
        .ok()
        .and_then(|p| dunce::canonicalize(p).ok());
    let mut visited: HashSet<&str> = HashSet::new();
    let mut stack: Vec<&str> = vec![root_pkg.id.as_str()];
    let mut local_dirs = BTreeSet::new();
    let mut local_crate_names = BTreeSet::new();
    let mut local_build_scripts = Vec::new();
    let mut lockfile_packages = BTreeSet::new();

    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        if let Some(pkg) = pkg_by_id.get(id) {
            if pkg.source.is_none() {
                if let Some(parent) = pkg.manifest_path.parent() {
                    let canon =
                        dunce::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
                    // Generated crates (`baml_<pkg>`, `connectors_<pkg>`) are
                    // pure functions of `.baml` files, and the BAML Rust SDK is
                    // pinned by `baml_version::CANONICAL_VERSION` (already in
                    // `ImpactSnapshot.toolchain`). Stop traversal here so we
                    // only track user-owned local crates and user dependencies.
                    let is_generated = generated_dir
                        .as_ref()
                        .is_some_and(|gen_dir| canon.starts_with(gen_dir));
                    let is_sdk = sdk_dir.as_ref().is_some_and(|sdk| canon.starts_with(sdk));
                    if is_generated || is_sdk {
                        continue;
                    }
                    lockfile_packages.insert(pkg.name.clone());
                    local_dirs.insert(canon.clone());
                    let mut pkg_crate_names = Vec::new();
                    let mut has_build_script = false;
                    for target in &pkg.targets {
                        if target.kind.iter().any(|k| k == "custom-build") {
                            has_build_script = true;
                        }
                        if target.kind.iter().any(|k| {
                            matches!(
                                k.as_str(),
                                "lib" | "rlib" | "cdylib" | "staticlib" | "dylib" | "proc-macro"
                            )
                        }) {
                            let crate_name = target.name.replace('-', "_");
                            local_crate_names.insert(crate_name.clone());
                            pkg_crate_names.push(crate_name);
                        }
                    }
                    if pkg_crate_names.is_empty() {
                        let crate_name = pkg.name.replace('-', "_");
                        local_crate_names.insert(crate_name.clone());
                        pkg_crate_names.push(crate_name);
                    }
                    if has_build_script {
                        local_build_scripts.push((pkg.name.clone(), pkg_crate_names, canon));
                    }
                }
            } else {
                lockfile_packages.insert(pkg.name.clone());
            }
        }
        if let Some(deps) = deps_by_id.get(id) {
            for dep in *deps {
                stack.push(dep.as_str());
            }
        }
    }

    Some(CargoClosure {
        local_dirs,
        local_crate_names,
        local_build_scripts,
        lockfile_packages,
    })
}

fn home_cargo_config_changed(home_dir: &Path, top: &Path, base_commit: &str) -> Result<bool> {
    let mut candidates = vec![
        home_dir.join(CARGO_TOML),
        home_dir.join("rust-toolchain.toml"),
        home_dir.join("rust-toolchain"),
    ];
    for dir in home_dir.ancestors() {
        if !dir.starts_with(top) {
            break;
        }
        candidates.push(dir.join(".cargo/config.toml"));
        candidates.push(dir.join(".cargo/config"));
    }
    for path in candidates {
        if file_changed_vs_commit(&path, top, base_commit)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn local_crate_dir_changed(
    dir: &Path,
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    only_rust_managed: bool,
    include_ignored: bool,
) -> Result<bool> {
    let pathspec = dir.to_string_lossy().into_owned();
    let baml_dir = home_dir.join(".baml");
    let home_lock = home_dir.join(CARGO_LOCK);
    let target_dir = dir.join("target");

    if has_hidden_index_flags(top, &pathspec)? {
        return Ok(true);
    }

    let diff = git_output(
        top,
        &[
            "--literal-pathspecs",
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            base_commit,
            "--",
            &pathspec,
        ],
    )?;
    let mut ls_args = vec!["--literal-pathspecs", "ls-files", "--others"];
    if !include_ignored {
        ls_args.push("--exclude-standard");
    }
    ls_args.extend(["-z", "--", &pathspec]);
    let untracked = git_output(top, &ls_args)?;

    for raw in diff
        .split(|&b| b == 0)
        .chain(untracked.split(|&b| b == 0))
        .filter(|p| !p.is_empty())
    {
        let rel = std::str::from_utf8(raw)?;
        let abs = top.join(rel);
        if abs.starts_with(&baml_dir) || abs.starts_with(&target_dir) {
            continue;
        }
        // `home/Cargo.lock` is diffed by `scoped_cargo_lock_changed` (scoped
        // to this package's resolved Cargo dependency closure) rather than
        // invalidating unconditionally here.
        if abs == home_lock {
            continue;
        }
        if only_rust_managed && !is_rust_managed_file(dir, &abs) {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}

fn scoped_cargo_lock_changed(
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    external_crates: &BTreeSet<String>,
) -> Result<bool> {
    let lock_path = home_dir.join(CARGO_LOCK);
    let head_bytes = match std::fs::symlink_metadata(&lock_path) {
        Ok(meta) if meta.is_file() => Some(std::fs::read(&lock_path)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        _ => return Ok(true),
    };
    let base_bytes = git_blob_single(top, base_commit, &lock_path)?;
    if head_bytes == base_bytes {
        return Ok(false);
    }
    let (Some(base_bytes), Some(head_bytes)) = (base_bytes, head_bytes) else {
        return Ok(true);
    };
    let (Ok(base_text), Ok(head_text)) = (
        std::str::from_utf8(&base_bytes),
        std::str::from_utf8(&head_bytes),
    ) else {
        return Ok(true);
    };
    let (Ok(base_entries), Ok(head_entries)) = (
        parse_lock_entries(base_text, external_crates),
        parse_lock_entries(head_text, external_crates),
    ) else {
        return Ok(true);
    };
    Ok(base_entries != head_entries)
}

fn parse_lock_entries(
    lockfile: &str,
    filter_names: &BTreeSet<String>,
) -> Result<BTreeSet<([String; 4], Vec<String>)>> {
    let table: toml::Table = lockfile.parse()?;
    let mut out = BTreeSet::new();
    for pkg in table
        .get("package")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        let get = |k: &str| {
            pkg.get(k)
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let name = get("name");
        if filter_names.contains(&name) {
            let mut deps: Vec<String> = pkg
                .get("dependencies")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml::Value::as_str)
                .map(str::to_owned)
                .collect();
            deps.sort();
            out.insert(([name, get("version"), get("source"), get("checksum")], deps));
        }
    }
    Ok(out)
}

/// Cargo's artifact subdirectory name inside `target/<triple>/` for `profile`.
pub(super) fn cargo_profile_dir_name(profile: baml_db::manifest::RustProfile) -> &'static str {
    match profile {
        baml_db::manifest::RustProfile::Release => "release",
        baml_db::manifest::RustProfile::Dev => "debug",
    }
}

/// Exact `.d` dep-info and `build.rs` stdout files emitted by Cargo for one
/// verified build configuration (`program_name:shared=...:strict=...`).
#[derive(Debug, Default, Serialize, Deserialize)]
struct ProgramBuildInputs {
    #[serde(default)]
    dep_info: BTreeMap<String, Vec<PathBuf>>,
    #[serde(default)]
    build_script_dep_info: BTreeMap<String, Vec<PathBuf>>,
    #[serde(default)]
    build_outputs: BTreeMap<String, Vec<PathBuf>>,
}

/// Per-build-configuration active input inventory persisted at
/// `target/<triple>/<profile_dir>/active-inputs.json`.
///
/// Keying by build configuration prevents one program (e.g. without a Cargo
/// feature when workspace-wide feature sharing is disabled) from overwriting
/// another program's active dep-info or build-script outputs, while rebuilding
/// the same configuration cleanly replaces its own superseded artifact hashes.
#[derive(Debug, Default, Serialize, Deserialize)]
struct ActiveBuildInputs {
    #[serde(default)]
    configs: BTreeMap<String, ProgramBuildInputs>,
    /// Program names whose Cargo build started writing to `profile_dir` and has
    /// not yet finished recording its new inputs. Non-empty means the inventory
    /// may be superseded by a newer interrupted Cargo generation, so readers
    /// refuse to trust it and fall back to scanning `profile_dir`.
    #[serde(default)]
    pending_configs: BTreeSet<String>,
}

const ACTIVE_INPUTS_FILE: &str = "active-inputs.json";

fn persist_invalidation(profile_dir: &Path, path: &Path, active: &ActiveBuildInputs) -> Result<()> {
    let write_res = (|| -> Result<()> {
        let json = serde_json::to_string_pretty(active)?;
        std::fs::create_dir_all(profile_dir)?;
        baml_rust_workspace::write_file_if_changed_atomic(path, &json)?;
        Ok(())
    })();
    if let Err(write_err) = write_res {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(remove_err) if remove_err.kind() == std::io::ErrorKind::NotFound => {
                return Err(write_err);
            }
            Err(remove_err) => {
                return Err(write_err.context(format!(
                    "also failed to remove stale `{}`: {remove_err}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Write-ahead invalidation called BEFORE spawning Cargo into `(triple, profile)`:
/// records `config_key` in `pending_configs` (creating a pending-only inventory
/// if the file does not yet exist) so that if Cargo is interrupted or fails
/// after producing newer `.d` / `build/` outputs, Tier 1 refuses to trust an
/// incomplete inventory until every pending configuration records successfully.
pub(super) fn mark_active_build_in_flight(
    home_dir: &Path,
    triple: &str,
    profile: baml_db::manifest::RustProfile,
    config_key: &str,
) -> Result<()> {
    let profile_dir = RustDirs::of(home_dir)
        .target()
        .join(triple)
        .join(cargo_profile_dir_name(profile));
    let path = profile_dir.join(ACTIVE_INPUTS_FILE);
    let mut active = load_active_build_inputs_raw(&profile_dir).unwrap_or_default();
    if active.pending_configs.insert(config_key.to_owned()) || !path.is_file() {
        persist_invalidation(&profile_dir, &path, &active)?;
    }
    Ok(())
}

/// Invalidate `active-inputs.json` before a non-recording Cargo command (such as
/// `baml check --rust`) writes new dep-info artifacts into `(triple, profile)`.
/// Retains every previously recorded full configuration key in `pending_configs`
/// (while clearing stale paths) so rebuilding only one configuration never
/// restores trust in the inventory before all remaining configurations are also
/// refreshed.
pub(super) fn invalidate_active_build_inputs(
    home_dir: &Path,
    triple: &str,
    profile: baml_db::manifest::RustProfile,
) -> Result<()> {
    let profile_dir = RustDirs::of(home_dir)
        .target()
        .join(triple)
        .join(cargo_profile_dir_name(profile));
    let path = profile_dir.join(ACTIVE_INPUTS_FILE);
    let Some(mut active) = load_active_build_inputs_raw(&profile_dir) else {
        return Ok(());
    };
    let mut changed = false;
    for config_key in active.configs.keys() {
        if active.pending_configs.insert(config_key.clone()) {
            changed = true;
        }
    }
    if !active.configs.is_empty() {
        active.configs.clear();
        changed = true;
    }
    if changed {
        persist_invalidation(&profile_dir, &path, &active)?;
    }
    Ok(())
}

/// Atomically persist the active `.d` and `build.rs` stdout paths emitted by
/// Cargo for `(triple, profile, config_key)`, replacing any older records for
/// that exact build configuration (including removed build scripts) while
/// keeping other configurations intact, and clearing `config_key` from
/// `pending_configs`.
pub(super) fn record_active_build_inputs(
    home_dir: &Path,
    triple: &str,
    profile: baml_db::manifest::RustProfile,
    config_key: &str,
    dep_info: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_script_dep_info: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_outputs: &BTreeMap<String, BTreeSet<PathBuf>>,
) {
    let profile_dir = RustDirs::of(home_dir)
        .target()
        .join(triple)
        .join(cargo_profile_dir_name(profile));
    let path = profile_dir.join(ACTIVE_INPUTS_FILE);
    let mut active = load_active_build_inputs_raw(&profile_dir).unwrap_or_default();
    if dep_info.is_empty() && build_script_dep_info.is_empty() && build_outputs.is_empty() {
        return;
    }
    active.configs.insert(
        config_key.to_owned(),
        ProgramBuildInputs {
            dep_info: dep_info
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
                .collect(),
            build_script_dep_info: build_script_dep_info
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
                .collect(),
            build_outputs: build_outputs
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
                .collect(),
        },
    );
    active.pending_configs.remove(config_key);
    if let Ok(json) = serde_json::to_string_pretty(&active) {
        let _ = std::fs::create_dir_all(&profile_dir);
        let _ = baml_rust_workspace::write_file_if_changed_atomic(&path, &json);
    }
}

fn load_active_build_inputs_raw(profile_dir: &Path) -> Option<ActiveBuildInputs> {
    let text = std::fs::read_to_string(profile_dir.join(ACTIVE_INPUTS_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

fn load_active_build_inputs(profile_dir: &Path) -> Option<ActiveBuildInputs> {
    let active = load_active_build_inputs_raw(profile_dir)?;
    active.pending_configs.is_empty().then_some(active)
}

/// Whether `path` has Cargo's custom-build dep-info filename prefix
/// (`build_script_*.d` or `build-script-*.d`). Note that under Cargo's
/// `build-dir` layout, regular library `.d` files also live under
/// `<profile>/build/<pkg>/<hash>/out/<crate>-<hash>.d`, so we must check the
/// filename stem (in addition to Cargo's authoritative `target.kind` recorded
/// in `active-inputs.json`) rather than the `build/` directory component.
fn is_build_script_dep_filename(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem.starts_with("build_script_") || stem.starts_with("build-script-"))
}

fn is_in_active_profiles(
    path: &Path,
    canonical_target_profile: &Path,
    canonical_host_profile: Option<&Path>,
) -> bool {
    path.is_file()
        && dunce::canonicalize(path).is_ok_and(|c| {
            c.starts_with(canonical_target_profile)
                || canonical_host_profile.is_some_and(|h| c.starts_with(h))
        })
}

/// Inspect Cargo `.d` dep-info files in the active target and host profile
/// directories (`target/<triple>/<profile_dir>/` and `target/<profile_dir>/`
/// for proc-macros / build-dependencies) for local crates to catch
/// `include_str!` / `include_bytes!` / `include!` inputs.
///
/// Uses the exact active `.d` paths recorded per build configuration from
/// Cargo's `compiler-artifact` JSON output when available (excluding superseded
/// hashes and unrelated profiles), falling back to scanning only the active
/// target/host profile directories for crates not yet recorded.
///
/// Env vars unconditionally synthesized by Cargo for every compiled crate from
/// `Cargo.toml` and the manifest path (which are already checked by Tier 1).
/// Intentionally excludes user-configurable vars such as `CARGO_HOME`,
/// `CARGO_TARGET_DIR`, or `RUSTFLAGS`, as well as `OUT_DIR` (which is only
/// synthesized for crates with a verified-clean `build.rs`).
fn is_cargo_synthesized_env_dep(key: &str) -> bool {
    matches!(
        key,
        "CARGO_CRATE_NAME"
            | "CARGO_MANIFEST_DIR"
            | "CARGO_MANIFEST_PATH"
            | "CARGO_PKG_AUTHORS"
            | "CARGO_PKG_DESCRIPTION"
            | "CARGO_PKG_HOMEPAGE"
            | "CARGO_PKG_LICENSE"
            | "CARGO_PKG_LICENSE_FILE"
            | "CARGO_PKG_NAME"
            | "CARGO_PKG_README"
            | "CARGO_PKG_REPOSITORY"
            | "CARGO_PKG_RUST_VERSION"
            | "CARGO_PKG_VERSION"
            | "CARGO_PKG_VERSION_MAJOR"
            | "CARGO_PKG_VERSION_MINOR"
            | "CARGO_PKG_VERSION_PATCH"
            | "CARGO_PKG_VERSION_PRE"
    )
}

/// Returns `Ok(true)` (conservatively dirty) whenever neither active profile
/// directory exists or any local crate lacks a readable `.d` file.
#[cfg(test)]
fn dep_info_external_inputs_changed(
    home_dir: &Path,
    profile_dir: &Path,
    host_profile_dir: &Path,
    top: &Path,
    base_commit: &str,
    local_crate_names: &BTreeSet<String>,
) -> Result<bool> {
    dep_info_external_inputs_changed_with_envs(
        home_dir,
        profile_dir,
        host_profile_dir,
        top,
        base_commit,
        local_crate_names,
        &BTreeMap::new(),
    )
}

/// Per-crate build-script metadata for verified-clean `build.rs` targets:
/// maps `crate_name` -> `(underscored_pkg_name, emitted_rustc_env_keys)`.
type BuildScriptEnvs = BTreeMap<String, (String, BTreeSet<String>)>;

fn dep_info_external_inputs_changed_with_envs(
    home_dir: &Path,
    profile_dir: &Path,
    host_profile_dir: &Path,
    top: &Path,
    base_commit: &str,
    local_crate_names: &BTreeSet<String>,
    build_script_envs: &BuildScriptEnvs,
) -> Result<bool> {
    if local_crate_names.is_empty() {
        return Ok(false);
    }
    if !profile_dir.is_dir() && !host_profile_dir.is_dir() {
        return Ok(true);
    }
    let canonical_profile =
        dunce::canonicalize(profile_dir).unwrap_or_else(|_| profile_dir.to_path_buf());
    let canonical_host = host_profile_dir.is_dir().then(|| {
        dunce::canonicalize(host_profile_dir).unwrap_or_else(|_| host_profile_dir.to_path_buf())
    });
    let active = load_active_build_inputs(profile_dir);
    // `(crate_name, dep_info_path, is_custom_build_script)`
    let mut active_files: BTreeSet<(String, PathBuf, bool)> = BTreeSet::new();
    let mut fallback_crates: BTreeSet<&str> = BTreeSet::new();

    for krate in local_crate_names {
        // Collect verified active `.d` paths across ALL recorded configurations
        // that include `krate` (so distinct programs with different features
        // never drop each other's inputs, while superseded hashes within each
        // configuration remain excluded).
        let mut matched_paths: Vec<(PathBuf, bool)> = Vec::new();
        let mut has_target_dep = false;
        let mut has_build_dep = false;
        let mut all_valid = true;
        let build_pkg_key = build_script_envs.get(krate).map(|(pkg, _)| pkg.as_str());
        if let Some(active) = active.as_ref() {
            for cfg in active.configs.values() {
                if let Some(paths) = cfg.dep_info.get(krate) {
                    if paths.is_empty()
                        || !paths.iter().all(|p| {
                            is_in_active_profiles(p, &canonical_profile, canonical_host.as_deref())
                        })
                    {
                        all_valid = false;
                        break;
                    }
                    has_target_dep = true;
                    matched_paths.extend(paths.iter().cloned().map(|p| (p, false)));
                }
                if let Some(pkg_key) = build_pkg_key {
                    let bs_keys = if pkg_key == krate.as_str() {
                        [Some(pkg_key), None]
                    } else {
                        [Some(pkg_key), Some(krate.as_str())]
                    };
                    for key in bs_keys.into_iter().flatten() {
                        if let Some(paths) = cfg.build_script_dep_info.get(key) {
                            if paths.is_empty()
                                || !paths.iter().all(|p| {
                                    is_in_active_profiles(
                                        p,
                                        &canonical_profile,
                                        canonical_host.as_deref(),
                                    )
                                })
                            {
                                all_valid = false;
                                break;
                            }
                            has_build_dep = true;
                            matched_paths.extend(paths.iter().cloned().map(|p| (p, true)));
                        }
                    }
                }
                if !all_valid {
                    break;
                }
            }
        }
        let needs_build_dep = build_pkg_key.is_some() && !has_build_dep;
        if all_valid && has_target_dep && !needs_build_dep {
            for (path, is_build_script) in matched_paths {
                active_files.insert((krate.clone(), path, is_build_script));
            }
        } else {
            fallback_crates.insert(krate.as_str());
        }
    }

    let mut seen_fallback: HashSet<&str> = HashSet::new();
    let mut seen_fallback_build: HashSet<&str> = HashSet::new();
    let needed_fallback_build: HashSet<&str> = fallback_crates
        .iter()
        .copied()
        .filter(|&krate| build_script_envs.contains_key(krate))
        .collect();
    if !fallback_crates.is_empty() {
        let mut stack: Vec<PathBuf> = Vec::new();
        if profile_dir.is_dir() {
            stack.push(profile_dir.to_path_buf());
        }
        if host_profile_dir.is_dir() && host_profile_dir != profile_dir {
            stack.push(host_profile_dir.to_path_buf());
        }
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                return Ok(true);
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    return Ok(true);
                };
                let Ok(ft) = entry.file_type() else {
                    return Ok(true);
                };
                if ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                if ft.is_dir() {
                    let name = entry.file_name();
                    if name == "incremental" || name == "symbol-hashes" || name == ".fingerprint" {
                        continue;
                    }
                    stack.push(path);
                } else if ft.is_file() && path.extension().is_some_and(|e| e == "d") {
                    if is_build_script_dep_filename(&path) {
                        // Match `build/<pkg>-<hash>/build_script_*.d` or
                        // `build/<pkg>/<hash>/out/build_script_*.d` to its crate
                        // name and mark `is_build_script = true`.
                        let canon = dunce::canonicalize(&path).unwrap_or_else(|_| path.clone());
                        let pkg_dir_name = std::iter::once(canonical_profile.as_path())
                            .chain(canonical_host.as_deref())
                            .find_map(|root| {
                                let rel = canon.strip_prefix(root).ok()?;
                                let mut comps = rel.components();
                                if comps.next()?.as_os_str() != "build" {
                                    return None;
                                }
                                comps.next()?.as_os_str().to_str().map(str::to_owned)
                            });
                        if let Some(dir_name) = pkg_dir_name {
                            let matches_build_dir = |name: &str| {
                                dir_name == name
                                    || dir_name.replace('-', "_") == name
                                    || dir_name.rsplit_once('-').is_some_and(|(prefix, hash)| {
                                        !hash.is_empty()
                                            && hash.bytes().all(|b| b.is_ascii_hexdigit())
                                            && (prefix == name || prefix.replace('-', "_") == name)
                                    })
                            };
                            for &krate in &needed_fallback_build {
                                let pkg_key = build_script_envs
                                    .get(krate)
                                    .map_or(krate, |(pkg, _)| pkg.as_str());
                                if matches_build_dir(krate) || matches_build_dir(pkg_key) {
                                    seen_fallback_build.insert(krate);
                                    active_files.insert((krate.to_owned(), path.clone(), true));
                                }
                            }
                        }
                    } else if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                        && let Some(&matched_crate) = fallback_crates.iter().find(|&&krate| {
                            stem == krate
                                || stem == format!("lib{krate}")
                                || stem.starts_with(&format!("{krate}-"))
                                || stem.starts_with(&format!("lib{krate}-"))
                        })
                    {
                        seen_fallback.insert(matched_crate);
                        active_files.insert((matched_crate.to_owned(), path, false));
                    }
                }
            }
        }
        if seen_fallback.len() < fallback_crates.len()
            || !needed_fallback_build.is_subset(&seen_fallback_build)
        {
            return Ok(true);
        }
    }

    let baml_dir = home_dir.join(".baml");
    let mut extra_paths: BTreeSet<PathBuf> = BTreeSet::new();
    for (krate, path, is_build_script) in active_files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Ok(true);
        };
        let is_custom_build = is_build_script || is_build_script_dep_filename(&path);
        // rustc records `env!`/`option_env!` inputs as `# env-dep:NAME=VALUE`
        // (or `# env-dep:NAME` when unset). Unless the variable is synthesized
        // by Cargo from tracked manifest metadata or (for non-build-script
        // targets only) unconditionally overridden by this crate's own
        // verified-clean `build.rs` (`cargo:rustc-env=` or `OUT_DIR`), treat it
        // as dirty so Tier 2 can verify compiled symbols.
        for line in text.lines() {
            if let Some(rest) = line.trim_start().strip_prefix("# env-dep:") {
                let key = rest.split_once('=').map_or(rest, |(k, _)| k);
                let allowed_by_build_script = !is_custom_build
                    && build_script_envs
                        .get(&krate)
                        .is_some_and(|(_, vars)| vars.contains(key));
                if !is_cargo_synthesized_env_dep(key) && !allowed_by_build_script {
                    return Ok(true);
                }
            }
        }
        for dep in parse_dep_info_paths(&text) {
            let abs = if dep.is_absolute() {
                dep
            } else {
                home_dir.join(dep)
            };
            let Some(resolved) = canonicalize_or_resolve_missing(&abs, top) else {
                return Ok(true);
            };
            // Verify EVERY discovered `.d` input outside `.baml/` against
            // `base_commit` (do not skip `.rs` files inside `local_dirs`,
            // because a gitignored `include!("generated.rs")` is skipped
            // by `local_crate_dir_changed`).
            if !resolved.starts_with(&baml_dir) {
                extra_paths.insert(resolved);
            }
        }
    }
    for path in extra_paths {
        if !path.starts_with(top) || file_changed_vs_commit(&path, top, base_commit)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
fn build_script_external_inputs_changed(
    home_dir: &Path,
    profile_dir: &Path,
    host_profile_dir: &Path,
    top: &Path,
    base_commit: &str,
    local_build_scripts: &[(String, PathBuf)],
) -> Result<bool> {
    let expanded: Vec<(String, Vec<String>, PathBuf)> = local_build_scripts
        .iter()
        .map(|(pkg, dir)| (pkg.clone(), vec![pkg.replace('-', "_")], dir.clone()))
        .collect();
    Ok(inspect_build_script_external_inputs(
        home_dir,
        profile_dir,
        host_profile_dir,
        top,
        base_commit,
        &expanded,
    )?
    .is_none())
}

/// Inspect Cargo build-script output files in the active target and host
/// profile `build/` directories for local crates with a `custom-build`
/// (`build.rs`) target to catch `cargo:rerun-if-changed` /
/// `cargo::rerun-if-changed` inputs and `rerun-if-env-changed` dependencies.
///
/// Uses the exact active build-script stdout files recorded per build
/// configuration from Cargo's `build-script-executed` JSON output when
/// available (excluding superseded hashes and unrelated profiles), falling back
/// to scanning only `profile_dir/build/` and `host_profile_dir/build/`.
///
/// Returns `Ok(None)` when any build-script input changed or could not be
/// verified; returns `Ok(Some(map))` when all build scripts are clean, where
/// `map` records per crate the env-var keys unconditionally set by Cargo or its
/// verified-clean `build.rs` (`OUT_DIR` plus any `cargo:rustc-env=KEY=...`
/// present in every active output for that package).
fn inspect_build_script_external_inputs(
    home_dir: &Path,
    profile_dir: &Path,
    host_profile_dir: &Path,
    top: &Path,
    base_commit: &str,
    local_build_scripts: &[(String, Vec<String>, PathBuf)],
) -> Result<Option<BuildScriptEnvs>> {
    if local_build_scripts.is_empty() {
        return Ok(Some(BTreeMap::new()));
    }
    if !profile_dir.is_dir() && !host_profile_dir.is_dir() {
        return Ok(None);
    }
    let canonical_profile =
        dunce::canonicalize(profile_dir).unwrap_or_else(|_| profile_dir.to_path_buf());
    let canonical_host = host_profile_dir.is_dir().then(|| {
        dunce::canonicalize(host_profile_dir).unwrap_or_else(|_| host_profile_dir.to_path_buf())
    });
    let active = load_active_build_inputs(profile_dir);

    // Lazily scan active target + host `build/` dirs only if some build script
    // was not covered by `active-inputs.json`.
    let mut scanned_outputs: Option<Vec<(String, PathBuf, bool)>> = None;
    let baml_dir = home_dir.join(".baml");
    let mut extra_paths: BTreeSet<PathBuf> = BTreeSet::new();
    let mut crate_rustc_envs: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();

    for (pkg_name, crate_names, manifest_dir) in local_build_scripts {
        let underscored = pkg_name.replace('-', "_");
        let mut recorded_outputs: BTreeSet<PathBuf> = BTreeSet::new();
        let mut all_valid = true;
        if let Some(active) = active.as_ref() {
            for cfg in active.configs.values() {
                if let Some(paths) = cfg.build_outputs.get(&underscored) {
                    if paths.is_empty()
                        || !paths.iter().all(|p| {
                            is_in_active_profiles(p, &canonical_profile, canonical_host.as_deref())
                        })
                    {
                        all_valid = false;
                        break;
                    }
                    recorded_outputs.extend(paths.iter().cloned());
                }
            }
        }
        let output_files: Vec<PathBuf> = if all_valid && !recorded_outputs.is_empty() {
            recorded_outputs.into_iter().collect()
        } else {
            let build_outputs = match scanned_outputs.as_ref() {
                Some(cached) => cached,
                None => {
                    let mut found = Vec::new();
                    let mut dirs = vec![profile_dir.join("build")];
                    if host_profile_dir != profile_dir {
                        dirs.push(host_profile_dir.join("build"));
                    }
                    for build_dir in dirs {
                        if !build_dir.exists() {
                            continue;
                        }
                        let Ok(build_entries) = std::fs::read_dir(&build_dir) else {
                            return Ok(None);
                        };
                        for b_entry in build_entries {
                            let Ok(b_entry) = b_entry else {
                                return Ok(None);
                            };
                            let Ok(b_ft) = b_entry.file_type() else {
                                return Ok(None);
                            };
                            if b_ft.is_symlink() || !b_ft.is_dir() {
                                continue;
                            }
                            let b_path = b_entry.path();
                            let Some(dir_name) = b_entry.file_name().to_str().map(str::to_owned)
                            else {
                                continue;
                            };
                            // Classic layout: `build/<pkg>-<hash>/output`
                            let classic_output = b_path.join("output");
                            if classic_output.is_file() {
                                found.push((dir_name.clone(), classic_output, false));
                            }
                            // New layout: `build/<pkg>/<hash>/run/stdout`
                            let Ok(hash_entries) = std::fs::read_dir(&b_path) else {
                                return Ok(None);
                            };
                            for h_entry in hash_entries {
                                let Ok(h_entry) = h_entry else {
                                    return Ok(None);
                                };
                                let Ok(h_ft) = h_entry.file_type() else {
                                    return Ok(None);
                                };
                                if h_ft.is_symlink() || !h_ft.is_dir() {
                                    continue;
                                }
                                let new_stdout = h_entry.path().join("run/stdout");
                                if new_stdout.is_file() {
                                    found.push((dir_name.clone(), new_stdout, true));
                                }
                            }
                        }
                    }
                    scanned_outputs.insert(found)
                }
            };
            build_outputs
                .iter()
                .filter_map(|(dir_name, output_file, exact_name)| {
                    let matched = if *exact_name {
                        dir_name == pkg_name || dir_name == &underscored
                    } else {
                        matches_cargo_hash_dir(dir_name, pkg_name)
                            || matches_cargo_hash_dir(dir_name, &underscored)
                    };
                    matched.then(|| output_file.clone())
                })
                .collect()
        };

        if output_files.is_empty() {
            return Ok(None);
        }
        let mut common_envs: Option<BTreeSet<String>> = None;
        for output_file in output_files {
            let Ok(text) = std::fs::read_to_string(&output_file) else {
                return Ok(None);
            };
            let mut file_envs: BTreeSet<String> = ["OUT_DIR".to_string()].into_iter().collect();
            let mut saw_rerun_if_changed = false;
            for line in text.lines() {
                let Some(directive) = line
                    .strip_prefix("cargo::")
                    .or_else(|| line.strip_prefix("cargo:"))
                else {
                    continue;
                };
                if directive.starts_with("rerun-if-env-changed=") {
                    // Environment variables are outside git history; stay dirty
                    // (Tier 2 can still narrow if compiled objects match).
                    return Ok(None);
                }
                if let Some(rest) = directive.strip_prefix("rustc-env=")
                    && let Some((k, _)) = rest.split_once('=')
                    && !k.is_empty()
                {
                    file_envs.insert(k.to_owned());
                }
                if let Some(raw_path) = directive.strip_prefix("rerun-if-changed=") {
                    let raw_path = raw_path.trim();
                    if raw_path.is_empty() {
                        continue;
                    }
                    saw_rerun_if_changed = true;
                    let p = PathBuf::from(raw_path);
                    let abs = if p.is_absolute() {
                        p
                    } else {
                        manifest_dir.join(p)
                    };
                    let Some(resolved) = canonicalize_or_resolve_missing(&abs, top) else {
                        return Ok(None);
                    };
                    // Verify EVERY watched path outside `.baml/` directly against
                    // `base_commit`, including deleted paths, in-crate non-Rust
                    // data files, and gitignored `.rs` files.
                    if !resolved.starts_with(&baml_dir) {
                        extra_paths.insert(resolved);
                    }
                }
            }
            if !saw_rerun_if_changed {
                // Without any `cargo:rerun-if-changed=` directive, Cargo uses
                // default package-file tracking across all files in
                // `manifest_dir` (including non-Rust data files skipped when
                // `only_rust_managed = true`).
                if !manifest_dir.starts_with(top)
                    || local_crate_dir_changed(
                        manifest_dir,
                        home_dir,
                        top,
                        base_commit,
                        false,
                        true,
                    )?
                {
                    return Ok(None);
                }
            }
            common_envs = Some(match common_envs {
                None => file_envs,
                Some(prev) => prev.intersection(&file_envs).cloned().collect(),
            });
        }
        if let Some(envs) = common_envs {
            for crate_name in crate_names {
                crate_rustc_envs
                    .entry(crate_name.clone())
                    .and_modify(|(_, existing)| {
                        *existing = existing.intersection(&envs).cloned().collect();
                    })
                    .or_insert_with(|| (underscored.clone(), envs.clone()));
            }
        }
    }

    for path in extra_paths {
        if !path.starts_with(top) || path_changed_vs_commit(&path, top, base_commit)? {
            return Ok(None);
        }
    }
    Ok(Some(crate_rustc_envs))
}

fn matches_cargo_hash_dir(dir_name: &str, pkg_name: &str) -> bool {
    let Some(rest) = dir_name.strip_prefix(pkg_name) else {
        return false;
    };
    let Some(hash) = rest.strip_prefix('-') else {
        return false;
    };
    !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Walk `path` components left-to-right to normalize ordinary paths (including
/// deleted files with `..`) while conservatively returning `None` (dirty) if:
/// - any component of the watched path is a symlink inside or outside `top`
///   (only OS ancestor symlinks strictly leading to `top`, such as macOS
///   `/var -> /private/var`, are permitted, because retargeting a symlink
///   inside the repo changes the watched input even when both targets are
///   unchanged relative to `base_commit`), or
/// - `..` appears after a missing component whose symlink status cannot be
///   determined.
fn canonicalize_or_resolve_missing(path: &Path, top: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut cur = PathBuf::new();
    let mut in_missing = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => cur.push(p.as_os_str()),
            Component::RootDir => cur.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if in_missing {
                    // Cannot safely collapse `..` over a missing directory that
                    // may have been a symlink.
                    return None;
                }
                if !cur.pop() {
                    return None;
                }
            }
            Component::Normal(part) => {
                cur.push(part);
                if !in_missing {
                    match std::fs::symlink_metadata(&cur) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            let canon = dunce::canonicalize(&cur).ok()?;
                            // Permit only strict OS ancestor symlinks above `top`
                            // (e.g. `/var -> /private/var` on macOS). Reject any
                            // symlink resolving to `top` itself or below `top` so
                            // package-internal symlinks targeting the repo root
                            // (`app/root -> ..`) or another file are always dirty.
                            if canon != *top && top.starts_with(&canon) {
                                cur = canon;
                            } else {
                                return None;
                            }
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            in_missing = true;
                        }
                        Err(_) => return None,
                    }
                }
            }
        }
    }
    Some(cur)
}

/// Whether any tracked file under `pathspec` carries a git index flag
/// (`assume-unchanged` = lowercase tag, or `skip-worktree` = `S`) that can hide
/// working-tree edits from `git diff`.
fn has_hidden_index_flags(top: &Path, pathspec: &str) -> Result<bool> {
    let listing = git_output(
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
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        if let Some(&tag) = entry.first()
            && (tag.is_ascii_lowercase() || tag == b'S')
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn path_changed_vs_commit(abs_path: &Path, top: &Path, base_commit: &str) -> Result<bool> {
    match std::fs::symlink_metadata(abs_path) {
        Ok(meta) if meta.is_dir() => {
            let Ok(rel) = abs_path.strip_prefix(top) else {
                return Ok(true);
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if has_hidden_index_flags(top, &rel_str)? {
                return Ok(true);
            }
            let diff = git_output(
                top,
                &[
                    "--literal-pathspecs",
                    "diff",
                    "--name-only",
                    base_commit,
                    "--",
                    &rel_str,
                ],
            )?;
            if !diff.is_empty() {
                return Ok(true);
            }
            // Omit `--exclude-standard` so even gitignored files inside a
            // watched directory conservatively mark the package dirty.
            let untracked = git_output(
                top,
                &[
                    "--literal-pathspecs",
                    "ls-files",
                    "--others",
                    "--",
                    &rel_str,
                ],
            )?;
            Ok(!untracked.is_empty())
        }
        Ok(meta) if meta.is_file() => file_changed_vs_commit(abs_path, top, base_commit),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Missing on disk now: check if either a file or directory existed
            // at `base_commit`.
            let Ok(rel) = abs_path.strip_prefix(top) else {
                return Ok(true);
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let tree = git_output(
                top,
                &["ls-tree", "-r", "--name-only", base_commit, "--", &rel_str],
            )?;
            Ok(!tree.is_empty())
        }
        _ => Ok(true),
    }
}

fn parse_dep_info_paths(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let Some((_, rhs)) = line.split_once(": ") else {
            continue;
        };
        let mut current = String::new();
        let mut chars = rhs.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' && chars.peek() == Some(&' ') {
                current.push(' ');
                chars.next();
            } else if c.is_whitespace() {
                if !current.is_empty() {
                    out.push(PathBuf::from(std::mem::take(&mut current)));
                }
            } else {
                current.push(c);
            }
        }
        if !current.is_empty() {
            out.push(PathBuf::from(current));
        }
    }
    out
}

fn file_changed_vs_commit(abs_path: &Path, top: &Path, base_commit: &str) -> Result<bool> {
    let current = match std::fs::symlink_metadata(abs_path) {
        Ok(meta) if meta.is_file() => Some(std::fs::read(abs_path)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        _ => return Ok(true),
    };
    let base = git_blob_single(top, base_commit, abs_path)?;
    Ok(current != base)
}

fn git_blob_single(top: &Path, commit: &str, abs_path: &Path) -> Result<Option<Vec<u8>>> {
    let Ok(rel) = abs_path.strip_prefix(top) else {
        return Ok(None);
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    let spec = format!("{commit}:{rel}");
    let out = Command::new("git")
        .current_dir(top)
        .args(["cat-file", "-p", &spec])
        .output()?;
    if out.status.success() {
        Ok(Some(out.stdout))
    } else {
        Ok(None)
    }
}

fn git_output(top: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git").current_dir(top).args(args).output()?;
    anyhow::ensure!(
        out.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(out.stdout)
}

fn resolve_git_head(dir: &Path) -> Option<(PathBuf, String)> {
    let top_out = Command::new("git")
        .current_dir(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !top_out.status.success() {
        return None;
    }
    let top = PathBuf::from(
        String::from_utf8(top_out.stdout)
            .ok()?
            .trim_end_matches(['\n', '\r']),
    );
    let top = dunce::canonicalize(&top).ok()?;
    let head_out = Command::new("git")
        .current_dir(&top)
        .args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .output()
        .ok()?;
    if !head_out.status.success() {
        return None;
    }
    let commit = String::from_utf8(head_out.stdout).ok()?.trim().to_owned();
    (!commit.is_empty()).then_some((top, commit))
}

fn repo_rel_key(top: &Path, abs_dir: &Path) -> Option<String> {
    let rel = abs_dir.strip_prefix(top).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_managed_file_classification_separates_rust_from_baml_and_data() {
        let root = Path::new("/repo/packages/crypto");
        assert!(is_rust_managed_file(root, &root.join("Cargo.toml")));
        assert!(is_rust_managed_file(root, &root.join("Cargo.lock")));
        assert!(is_rust_managed_file(root, &root.join("build.rs")));
        assert!(is_rust_managed_file(root, &root.join("baml_src/lib.rs")));
        assert!(is_rust_managed_file(root, &root.join("src/hash.rs")));
        assert!(is_rust_managed_file(root, &root.join(".cargo/config.toml")));
        assert!(is_rust_managed_file(
            root,
            &root.join("rust-toolchain.toml")
        ));

        assert!(!is_rust_managed_file(root, &root.join("baml.toml")));
        assert!(!is_rust_managed_file(
            root,
            &root.join("baml_src/main.baml")
        ));
        assert!(!is_rust_managed_file(
            root,
            &root.join("fixtures/data.json")
        ));
    }

    #[test]
    fn parse_lock_entries_scopes_to_requested_crate_names() {
        let lock = r#"
version = 4

[[package]]
name = "serde"
version = "1.0.200"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaa"

[[package]]
name = "pdf_only"
version = "0.2.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "bbb"
"#;
        let lock_pdf_bumped = lock.replace("0.2.0", "0.3.0");
        let crypto_crates = BTreeSet::from(["serde".to_string()]);
        assert_eq!(
            parse_lock_entries(lock, &crypto_crates).unwrap(),
            parse_lock_entries(&lock_pdf_bumped, &crypto_crates).unwrap()
        );
        let pdf_crates = BTreeSet::from(["pdf_only".to_string()]);
        assert_ne!(
            parse_lock_entries(lock, &pdf_crates).unwrap(),
            parse_lock_entries(&lock_pdf_bumped, &pdf_crates).unwrap()
        );
        // Dependency-edge changes within a requested crate must also be detected.
        let lock_serde_dep_added = lock.replace(
            "checksum = \"aaa\"\n",
            "checksum = \"aaa\"\ndependencies = [\"serde_derive\"]\n",
        );
        assert_ne!(
            parse_lock_entries(lock, &crypto_crates).unwrap(),
            parse_lock_entries(&lock_serde_dep_added, &crypto_crates).unwrap()
        );
    }

    #[test]
    fn parse_dep_info_handles_escaped_spaces() {
        let text = "/target/libfoo.rlib: src/lib.rs /path/with\\ space/data.txt\n";
        let paths = parse_dep_info_paths(text);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("src/lib.rs"),
                PathBuf::from("/path/with space/data.txt"),
            ]
        );
    }

    #[test]
    fn missing_dep_info_conservatively_reports_dirty() {
        let tmp = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(tmp.path()).unwrap();
        let pkg_dir = home.join("pkg");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        let lib_rs = pkg_dir.join("lib.rs");
        std::fs::write(&lib_rs, "pub fn x() -> i64 { 1 }\n").unwrap();
        std::fs::write(home.join(".gitignore"), ".baml/\npkg/generated.rs\n").unwrap();

        let git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&home)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "--quiet", "--initial-branch=main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "base"]);

        let crates = BTreeSet::from(["my_pkg".to_string()]);
        let profile_dir = RustDirs::of(&home)
            .target()
            .join("x86_64-unknown-linux-gnu/debug");
        let host_profile_dir = RustDirs::of(&home).target().join("debug");

        // 1. Absent active profile dir must report dirty (`Ok(true)`).
        assert!(
            dep_info_external_inputs_changed(
                &home,
                &profile_dir,
                &host_profile_dir,
                &home,
                "HEAD",
                &crates
            )
            .unwrap(),
            "missing .baml/rust/target profile dir must be conservatively dirty"
        );

        // 2. Existing target dir without a `.d` file for `my_pkg` must also report dirty.
        let deps_dir = profile_dir.join("deps");
        std::fs::create_dir_all(&deps_dir).unwrap();
        std::fs::write(deps_dir.join("libother_crate-1234.d"), "out: src/lib.rs\n").unwrap();
        assert!(
            dep_info_external_inputs_changed(
                &home,
                &profile_dir,
                &host_profile_dir,
                &home,
                "HEAD",
                &crates
            )
            .unwrap(),
            "missing .d for local crate must be conservatively dirty"
        );

        // 3. Once `my_pkg` has a readable `.d` listing only clean committed files, it is clean.
        let active_d = deps_dir.join("libmy_pkg-abcd.d");
        std::fs::write(&active_d, format!("out: {}\n", lib_rs.display())).unwrap();
        assert!(
            !dep_info_external_inputs_changed(
                &home,
                &profile_dir,
                &host_profile_dir,
                &home,
                "HEAD",
                &crates
            )
            .unwrap(),
            "complete dep-info with only clean committed paths should be clean"
        );

        // 3a. Host-compiled proc-macro / build-dependency crates living under
        //     `target/debug/deps/` (active host profile) are also recognized cleanly.
        let host_deps = host_profile_dir.join("deps");
        std::fs::create_dir_all(&host_deps).unwrap();
        let host_macro_d = host_deps.join("libmy_macro-7777.d");
        std::fs::write(&host_macro_d, format!("out: {}\n", lib_rs.display())).unwrap();
        let crates_with_macro = BTreeSet::from(["my_pkg".to_string(), "my_macro".to_string()]);
        assert!(
            !dep_info_external_inputs_changed(
                &home,
                &profile_dir,
                &host_profile_dir,
                &home,
                "HEAD",
                &crates_with_macro
            )
            .unwrap(),
            "host-profile dep-info for local proc-macro/build-dep must be accepted"
        );

        // 3b. Superseded `.d` files (older hash with unresolvable `old_dir/../x.txt`
        //     and another profile's `.d`) must be ignored once `active-inputs.json`
        //     records the active `.d` file for `my_pkg` and `my_macro`.
        std::fs::write(
            deps_dir.join("libmy_pkg-0000.d"),
            "out: removed_dir/../stale.txt\n",
        )
        .unwrap();
        let other_profile_deps = RustDirs::of(&home)
            .target()
            .join("x86_64-unknown-linux-gnu/release/deps");
        std::fs::create_dir_all(&other_profile_deps).unwrap();
        std::fs::write(
            other_profile_deps.join("libmy_pkg-9999.d"),
            "out: /outside/repo/stale.txt\n",
        )
        .unwrap();
        record_active_build_inputs(
            &home,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            "program_a:shared=true:strict=false",
            &BTreeMap::from([
                ("my_pkg".to_string(), BTreeSet::from([active_d.clone()])),
                (
                    "my_macro".to_string(),
                    BTreeSet::from([host_macro_d.clone()]),
                ),
            ]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(
            !dep_info_external_inputs_changed(
                &home,
                &profile_dir,
                &host_profile_dir,
                &home,
                "HEAD",
                &crates_with_macro
            )
            .unwrap(),
            "superseded dep-info files must be excluded when active-inputs.json identifies active target+host .d files"
        );

        // 4. A gitignored `generated.rs` listed in active `.d` (e.g. `include!("generated.rs")`)
        //    must STILL mark dirty because it is not in HEAD!
        let gen_rs = pkg_dir.join("generated.rs");
        std::fs::write(&gen_rs, "pub const VAL: i64 = 1;\n").unwrap();
        std::fs::write(
            &active_d,
            format!("out: {} {}\n", lib_rs.display(), gen_rs.display()),
        )
        .unwrap();
        assert!(
            dep_info_external_inputs_changed(
                &home,
                &profile_dir,
                &host_profile_dir,
                &home,
                "HEAD",
                &crates
            )
            .unwrap(),
            "gitignored generated.rs in dep-info must mark dirty"
        );

        // 5. A symlink component in a `.d` watched path (even if retargeted to an
        //    unchanged committed target) must conservatively mark dirty!
        #[cfg(unix)]
        {
            let outside_a = home.join("outside_a");
            let outside_b = home.join("outside_b");
            std::fs::create_dir_all(&outside_a).unwrap();
            std::fs::create_dir_all(&outside_b).unwrap();
            std::fs::write(outside_a.join("data.txt"), "a").unwrap();
            std::fs::write(outside_b.join("data.txt"), "b").unwrap();
            let link = pkg_dir.join("link_data.txt");
            std::os::unix::fs::symlink("../outside_a/data.txt", &link).unwrap();
            git(&[
                "add",
                "outside_a/data.txt",
                "outside_b/data.txt",
                "pkg/link_data.txt",
            ]);
            git(&["commit", "--quiet", "-m", "add symlinked data"]);
            // Retarget `pkg/link_data.txt` -> `../outside_b/data.txt` (both targets match HEAD).
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink("../outside_b/data.txt", &link).unwrap();
            std::fs::write(
                &active_d,
                format!("out: {} {}\n", lib_rs.display(), link.display()),
            )
            .unwrap();
            assert!(
                dep_info_external_inputs_changed(
                    &home,
                    &profile_dir,
                    &host_profile_dir,
                    &home,
                    "HEAD",
                    &crates
                )
                .unwrap(),
                "watched path traversing a symlink must conservatively mark dirty"
            );
        }
    }

    #[test]
    fn tier1_returns_dirty_all_when_cargo_metadata_unavailable() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let baml_src = dir.join("baml_src");
        std::fs::create_dir_all(&baml_src).unwrap();
        let main_baml = baml_src.join("main.baml");
        std::fs::write(
            &main_baml,
            "//baml:effects none\nrust function ping() -> int\n",
        )
        .unwrap();
        // Deliberately no `Cargo.toml`, so `read_cargo_closure` returns `None`.
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "--quiet", "--initial-branch=main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "base"]);

        let mut db = ProjectDatabase::new();
        let root = db
            .add_source_root(baml_db::SourceRootSpec::new(
                &dir,
                SourceRootKind::Workspace,
            ))
            .unwrap();
        let text = std::fs::read_to_string(&main_baml).unwrap();
        db.set_root_files(root, [(main_baml.as_path(), text.as_str())])
            .unwrap();

        let host = crate::native_link::host_target_triple();
        let impact = tier1_package_impact(
            &db,
            root,
            &dir,
            &dir,
            &dir,
            "HEAD",
            &host,
            RustOptions::default(),
        );
        assert_eq!(
            impact,
            PackageRustImpact::DirtyAll,
            "when cargo metadata is unavailable, Tier 1 must stay DirtyAll even on clean HEAD"
        );
    }

    #[test]
    fn read_cargo_closure_respects_locked_flag_without_mutating_lockfile() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let manifest = dir.join("Cargo.toml");
        std::fs::write(
            &manifest,
            "[package]\nname = \"locked_probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "pub fn x() -> i64 { 1 }\n").unwrap();
        // Deliberately omit `Cargo.lock` so `cargo metadata --locked --offline` fails.
        let lockfile = dir.join("Cargo.lock");
        assert!(!lockfile.exists());

        let locked_opts = RustOptions {
            locked: true,
            ..RustOptions::default()
        };
        let closure = read_cargo_closure(&manifest, &dir, locked_opts);
        assert!(
            closure.is_none(),
            "--locked must return None (DirtyAll) when Cargo.lock is missing/stale"
        );
        assert!(
            !lockfile.exists(),
            "--locked must NOT retry without --locked and create Cargo.lock"
        );
    }

    #[test]
    fn build_script_external_inputs_detects_rerun_if_changed_and_env() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let pkg_dir = dir.join("app");
        let ext_file = dir.join("external.txt");
        let ext_dir = dir.join("ext_dir");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(&ext_file, "v1").unwrap();
        std::fs::write(ext_dir.join("a.txt"), "one").unwrap();

        let git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "--quiet", "--initial-branch=main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "base"]);

        let scripts = vec![("my-app".to_string(), pkg_dir.clone())];
        let profile_dir = RustDirs::of(&pkg_dir)
            .target()
            .join("x86_64-unknown-linux-gnu/debug");
        let host_profile_dir = RustDirs::of(&pkg_dir).target().join("debug");

        // 1. Missing active profile dir => conservatively dirty.
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap()
        );

        // 2. Unrelated prefix (`my-app-extra-<hash>`) must NOT satisfy `my-app`.
        let unrelated_dir = profile_dir.join("build/my-app-extra-0123456789abcdef");
        std::fs::create_dir_all(&unrelated_dir).unwrap();
        std::fs::write(unrelated_dir.join("output"), "").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap()
        );

        // 3. Matching build output watching `../external.txt` and `../ext_dir` is clean on HEAD.
        let build_out_dir = profile_dir.join("build/my-app-0123456789abcdef");
        std::fs::create_dir_all(&build_out_dir).unwrap();
        let output_file = build_out_dir.join("output");
        std::fs::write(
            &output_file,
            "cargo:rerun-if-changed=../external.txt\ncargo::rerun-if-changed=../ext_dir\n",
        )
        .unwrap();
        assert!(
            !build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap()
        );

        // 4. Editing `../external.txt` marks dirty.
        std::fs::write(&ext_file, "v2").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap()
        );
        std::fs::write(&ext_file, "v1").unwrap();
        assert!(
            !build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap()
        );

        // 4b. Multi-program configurations keep distinct active build-script outputs:
        //     recording program B (`../ext_dir`) must NOT discard program A's
        //     recorded output (`../external.txt`).
        let build_out_dir_b = profile_dir.join("build/my-app-fedcba9876543210");
        std::fs::create_dir_all(&build_out_dir_b).unwrap();
        let output_file_b = build_out_dir_b.join("output");
        std::fs::write(&output_file_b, "cargo:rerun-if-changed=../ext_dir\n").unwrap();
        record_active_build_inputs(
            &pkg_dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            "program_a:shared=false:strict=false",
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::from([("my_app".to_string(), BTreeSet::from([output_file.clone()]))]),
        );
        record_active_build_inputs(
            &pkg_dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            "program_b:shared=false:strict=false",
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::from([(
                "my_app".to_string(),
                BTreeSet::from([output_file_b.clone()]),
            )]),
        );
        std::fs::write(&ext_file, "v2").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap(),
            "program B's active-inputs entry must not overwrite program A's watched ../external.txt"
        );
        std::fs::write(&ext_file, "v1").unwrap();
        std::fs::remove_file(profile_dir.join(ACTIVE_INPUTS_FILE)).unwrap();
        std::fs::remove_dir_all(&build_out_dir_b).unwrap();

        // 5. Adding an untracked (or even gitignored!) file inside watched `../ext_dir` marks dirty.
        std::fs::write(dir.join(".gitignore"), "ext_dir/ignored.txt\n").unwrap();
        std::fs::write(ext_dir.join("ignored.txt"), "secret").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap(),
            "gitignored file inside watched directory must mark dirty"
        );
        std::fs::remove_file(ext_dir.join("ignored.txt")).unwrap();
        std::fs::remove_file(dir.join(".gitignore")).unwrap();

        // 5a. Tracked edits hidden by `assume-unchanged` in a watched directory must mark dirty.
        git(&["update-index", "--assume-unchanged", "ext_dir/a.txt"]);
        std::fs::write(ext_dir.join("a.txt"), "edited-hidden").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap(),
            "assume-unchanged tracked edit in watched directory must mark dirty"
        );
        git(&["update-index", "--no-assume-unchanged", "ext_dir/a.txt"]);
        std::fs::write(ext_dir.join("a.txt"), "one").unwrap();

        // 5b. Deleting watched `../external.txt` must resolve `..` cleanly and mark dirty!
        std::fs::remove_file(&ext_file).unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap(),
            "deleting watched ../external.txt must mark dirty"
        );
        std::fs::write(&ext_file, "v1").unwrap();

        // 5c. Editing an in-crate non-Rust data file watched by build.rs must mark dirty!
        let local_data = pkg_dir.join("data.txt");
        std::fs::write(&local_data, "local-v1").unwrap();
        git(&["add", "app/data.txt"]);
        git(&["commit", "--quiet", "-m", "add local data"]);
        std::fs::write(&output_file, "cargo:rerun-if-changed=data.txt\n").unwrap();
        assert!(
            !build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap()
        );
        std::fs::write(&local_data, "local-v2").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap(),
            "editing watched in-crate data.txt must mark dirty"
        );
        std::fs::write(&local_data, "local-v1").unwrap();

        // 5d. Any build.rs watch traversing a symlink (including retargeting `app/link`
        //     between two unchanged committed files OR targeting the repo root `..`)
        //     must conservatively mark dirty!
        #[cfg(unix)]
        {
            let outside_a = dir.join("outside_a");
            let outside_b = dir.join("outside_b");
            std::fs::create_dir_all(&outside_a).unwrap();
            std::fs::create_dir_all(&outside_b).unwrap();
            std::fs::write(outside_a.join("data.txt"), "a").unwrap();
            std::fs::write(outside_b.join("data.txt"), "b").unwrap();
            let link = pkg_dir.join("link");
            std::os::unix::fs::symlink("../outside_a/data.txt", &link).unwrap();
            let root_link = pkg_dir.join("root_link");
            std::os::unix::fs::symlink("..", &root_link).unwrap();
            git(&[
                "add",
                "outside_a/data.txt",
                "outside_b/data.txt",
                "app/link",
                "app/root_link",
            ]);
            git(&["commit", "--quiet", "-m", "add symlinked watches"]);
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink("../outside_b/data.txt", &link).unwrap();
            std::fs::write(&output_file, "cargo:rerun-if-changed=link\n").unwrap();
            assert!(
                build_script_external_inputs_changed(
                    &pkg_dir,
                    &profile_dir,
                    &host_profile_dir,
                    &dir,
                    "HEAD",
                    &scripts
                )
                .unwrap(),
                "build.rs watch through a symlink must conservatively mark dirty"
            );
            // Symlink resolving directly to repository root (`..`) must ALSO mark dirty!
            std::fs::write(
                &output_file,
                "cargo:rerun-if-changed=root_link/app/data.txt\n",
            )
            .unwrap();
            assert!(
                build_script_external_inputs_changed(
                    &pkg_dir,
                    &profile_dir,
                    &host_profile_dir,
                    &dir,
                    "HEAD",
                    &scripts
                )
                .unwrap(),
                "symlink resolving to repository root must conservatively mark dirty"
            );
        }

        // 6. `rerun-if-env-changed` stays conservatively dirty.
        std::fs::write(&output_file, "cargo::rerun-if-env-changed=MY_SECRET\n").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap()
        );
    }

    #[test]
    fn scoped_cargo_lock_detects_local_package_dependency_edge_swap() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init", "-q"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["config", "user.name", "Test"]);

        let base_lock = r#"version = 4

[[package]]
name = "app"
version = "0.1.0"
dependencies = [
 "reviewfoo 2.0.0",
]

[[package]]
name = "other"
version = "0.1.0"
dependencies = [
 "reviewfoo 1.0.0",
]

[[package]]
name = "reviewfoo"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaaa"

[[package]]
name = "reviewfoo"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "bbbb"
"#;
        std::fs::write(dir.join(CARGO_LOCK), base_lock).unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "init"]);

        // Closure for `app` includes both local `app` and external `reviewfoo`.
        let closure: BTreeSet<String> = ["app".to_string(), "reviewfoo".to_string()]
            .into_iter()
            .collect();

        // Swapping only `app`'s dependency edge from `reviewfoo 2.0.0` to
        // `reviewfoo 1.0.0` while both external `reviewfoo` entries remain
        // untouched in `Cargo.lock` must still report changed.
        let swapped = base_lock.replacen("\"reviewfoo 2.0.0\"", "\"reviewfoo 1.0.0\"", 1);
        std::fs::write(dir.join(CARGO_LOCK), swapped).unwrap();
        assert!(scoped_cargo_lock_changed(&dir, &dir, "HEAD", &closure).unwrap());

        // Restoring `app` and changing only `other`'s entry must stay clean.
        let unrelated = base_lock.replacen(
            "name = \"other\"\nversion = \"0.1.0\"",
            "name = \"other\"\nversion = \"0.2.0\"",
            1,
        );
        std::fs::write(dir.join(CARGO_LOCK), unrelated).unwrap();
        assert!(!scoped_cargo_lock_changed(&dir, &dir, "HEAD", &closure).unwrap());
    }

    #[test]
    fn dep_info_env_dep_lines_mark_dirty_and_are_not_parsed_as_paths() {
        let with_colon_env =
            "target/app.rlib: src/lib.rs\n# env-dep:MY_URL=http://a: b\n# env-dep:UNSET_VAR\n";
        assert_eq!(
            parse_dep_info_paths(with_colon_env),
            vec![PathBuf::from("src/lib.rs")]
        );

        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init", "-q"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["config", "user.name", "Test"]);

        let src_dir = dir.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            "pub fn f() -> &'static str { env!(\"MY_VAR\") }\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "init"]);

        let profile_dir = dir.join(".baml/rust/target/x86_64-unknown-linux-gnu/release");
        let host_profile_dir = dir.join(".baml/rust/target/release");
        std::fs::create_dir_all(&profile_dir).unwrap();
        let dep_file = profile_dir.join("libmy_pkg-abc.d");
        std::fs::write(
            &dep_file,
            format!(
                "libmy_pkg.rlib: {}\n# env-dep:MY_VAR=hello\n",
                src_dir.join("lib.rs").display()
            ),
        )
        .unwrap();

        let crates: BTreeSet<String> = ["my_pkg".to_string()].into_iter().collect();
        assert!(
            dep_info_external_inputs_changed(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
            )
            .unwrap(),
            "`# env-dep:` in a crate dep-info file must conservatively mark Tier 1 dirty"
        );

        // User-configurable `CARGO_HOME` and ambient `OUT_DIR` (without a
        // build script) must also remain dirty.
        for var in ["CARGO_HOME=/tmp/h", "OUT_DIR=/tmp/o"] {
            std::fs::write(
                &dep_file,
                format!(
                    "libmy_pkg.rlib: {}\n# env-dep:{var}\n",
                    src_dir.join("lib.rs").display()
                ),
            )
            .unwrap();
            assert!(
                dep_info_external_inputs_changed(
                    &dir,
                    &profile_dir,
                    &host_profile_dir,
                    &dir,
                    "HEAD",
                    &crates,
                )
                .unwrap(),
                "`# env-dep:{var}` must conservatively mark Tier 1 dirty"
            );
        }

        // Cargo-synthesized manifest metadata (`CARGO_PKG_VERSION`,
        // `CARGO_MANIFEST_DIR`) and env vars emitted by this crate's own
        // verified-clean `build.rs` (`cargo:rustc-env=MY_VAR=...` + `OUT_DIR`)
        // stay clean.
        std::fs::write(
            &dep_file,
            format!(
                "libmy_pkg.rlib: {}\n# env-dep:CARGO_PKG_VERSION=0.1.0\n# env-dep:MY_VAR=hello\n# env-dep:OUT_DIR=/tmp/out\n",
                src_dir.join("lib.rs").display()
            ),
        )
        .unwrap();
        let build_script_envs: BTreeMap<String, (String, BTreeSet<String>)> = [(
            "my_pkg".to_string(),
            (
                "my_pkg".to_string(),
                ["MY_VAR".to_string(), "OUT_DIR".to_string()]
                    .into_iter()
                    .collect(),
            ),
        )]
        .into_iter()
        .collect();
        // If a declared `build.rs` has no `.d` file in the fallback scan,
        // Tier 1 must stay conservatively dirty even when the library `.d`
        // exists.
        assert!(
            dep_info_external_inputs_changed_with_envs(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
                &build_script_envs,
            )
            .unwrap(),
            "missing custom-build .d file must stay dirty during fallback scan"
        );

        // Once a clean `build-script-build.d` exists, Cargo manifest metadata
        // and verified build.rs `rustc-env` vars stay clean.
        let build_script_dir = host_profile_dir.join("build/my-pkg-1234567890abcdef");
        std::fs::create_dir_all(&build_script_dir).unwrap();
        let build_script_d = build_script_dir.join("build-script-build.d");
        std::fs::write(
            &build_script_d,
            format!("build-script-build: {}\n", src_dir.join("lib.rs").display()),
        )
        .unwrap();
        assert!(
            !dep_info_external_inputs_changed_with_envs(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
                &build_script_envs,
            )
            .unwrap(),
            "Cargo manifest metadata and verified build.rs rustc-env vars should stay clean"
        );

        // However, if `build.rs` itself has `# env-dep:MY_VAR=...` (e.g.
        // `build.rs` reads ambient `env!("MY_VAR")` to emit `cargo:rustc-env=MY_VAR`),
        // `build.rs` must NOT inherit the library's `rustc-env` exemption.
        std::fs::write(
            &build_script_d,
            format!(
                "build-script-build: {}\n# env-dep:MY_VAR=hello\n",
                src_dir.join("lib.rs").display()
            ),
        )
        .unwrap();
        assert!(
            dep_info_external_inputs_changed_with_envs(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
                &build_script_envs,
            )
            .unwrap(),
            "build.rs's own `# env-dep:` must NOT inherit the library's rustc-env exemption (fallback scan)"
        );
        record_active_build_inputs(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog:shared=true:strict=false",
            &BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([dep_file.clone()]))]),
            &BTreeMap::from([(
                "my_pkg".to_string(),
                BTreeSet::from([build_script_d.clone()]),
            )]),
            &BTreeMap::new(),
        );
        assert!(
            dep_info_external_inputs_changed_with_envs(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
                &build_script_envs,
            )
            .unwrap(),
            "build.rs's own `# env-dep:` must NOT inherit the library's rustc-env exemption (active-inputs.json)"
        );

        // If the package later removes its build script (`build_script_envs`
        // empty), stale `build_script_dep_info` records in `active-inputs.json`
        // must be ignored instead of keeping the package permanently dirty.
        std::fs::write(
            &dep_file,
            format!(
                "libmy_pkg.rlib: {}\n# env-dep:CARGO_PKG_VERSION=0.1.0\n",
                src_dir.join("lib.rs").display()
            ),
        )
        .unwrap();
        assert!(
            !dep_info_external_inputs_changed_with_envs(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
                &BTreeMap::new(),
            )
            .unwrap(),
            "stale custom-build records must be ignored once a package removes its build script"
        );

        // An interrupted build (`mark_active_build_in_flight` without a
        // subsequent `record_active_build_inputs`) invalidates `active-inputs.json`
        // so Tier 1 refuses to trust the superseded inventory and falls back to
        // scanning all `.d` files (catching a newly generated `.d` file).
        let newer_d = profile_dir.join("libmy_pkg-newgen.d");
        std::fs::write(&newer_d, "libmy_pkg.rlib: /outside/repo/new.txt\n").unwrap();
        // While inventory is trusted, `newer_d` is ignored.
        assert!(
            !dep_info_external_inputs_changed_with_envs(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
                &BTreeMap::new(),
            )
            .unwrap()
        );
        mark_active_build_in_flight(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog:shared=true:strict=false",
        )
        .unwrap();
        assert!(
            dep_info_external_inputs_changed_with_envs(
                &dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &crates,
                &BTreeMap::new(),
            )
            .unwrap(),
            "in-flight build marker must force fallback scan so newer .d files are inspected"
        );

        // `invalidate_active_build_inputs` (called by `baml check --rust`)
        // preserves every full configuration key (including distinct modes of
        // the SAME program name, such as `shared=true` vs `shared=false`) in
        // `pending_configs` so rebuilding only one mode does not restore trust
        // in the inventory before all remaining configurations are refreshed.
        record_active_build_inputs(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog:shared=true:strict=false",
            &BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([dep_file.clone()]))]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        record_active_build_inputs(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog:shared=false:strict=false",
            &BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([dep_file.clone()]))]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        invalidate_active_build_inputs(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
        )
        .unwrap();
        // Rebuilding only `prog:shared=true:strict=false` must leave
        // `prog:shared=false:strict=false` pending (inventory untrusted).
        record_active_build_inputs(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog:shared=true:strict=false",
            &BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([dep_file.clone()]))]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(
            load_active_build_inputs(&profile_dir).is_none(),
            "rebuilding only shared=true must not restore trust while shared=false remains invalidated"
        );
        // Rebuilding `prog:shared=false:strict=false` completes coverage and
        // restores trust.
        record_active_build_inputs(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog:shared=false:strict=false",
            &BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([dep_file.clone()]))]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(
            load_active_build_inputs(&profile_dir).is_some(),
            "rebuilding all invalidated configurations should restore inventory trust"
        );

        // Cold-start `mark_active_build_in_flight` creates a pending-only
        // inventory even when no `active-inputs.json` existed yet, so an
        // interrupted build of A cannot be masked by a later build of B.
        std::fs::remove_file(profile_dir.join(ACTIVE_INPUTS_FILE)).unwrap();
        mark_active_build_in_flight(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog_a:shared=false:strict=false",
        )
        .unwrap();
        record_active_build_inputs(
            &dir,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            "prog_b:shared=false:strict=false",
            &BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([dep_file]))]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(
            load_active_build_inputs(&profile_dir).is_none(),
            "interrupted cold-start build of prog_a must keep inventory untrusted after prog_b builds"
        );
    }

    #[test]
    fn build_script_without_rerun_if_changed_tracks_non_rust_package_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init", "-q"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["config", "user.name", "Test"]);

        let pkg_dir = dir.join("app");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(pkg_dir.join("data.txt"), "v1\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "init"]);

        let profile_dir = pkg_dir.join(".baml/rust/target/x86_64-unknown-linux-gnu/debug");
        let host_profile_dir = pkg_dir.join(".baml/rust/target/debug");
        let out_dir = profile_dir.join("build/my-app-1234567890abcdef");
        std::fs::create_dir_all(&out_dir).unwrap();
        // Build script emits `cargo:rustc-env=` WITHOUT any `rerun-if-changed=`.
        std::fs::write(out_dir.join("output"), "cargo:rustc-env=VALUE=v1\n").unwrap();
        let scripts = vec![("my-app".to_string(), pkg_dir.clone())];

        assert!(
            !build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap(),
            "clean package with default build-script tracking should stay clean"
        );

        // Editing an in-package non-Rust data file must mark dirty when no
        // `rerun-if-changed` directive was emitted.
        std::fs::write(pkg_dir.join("data.txt"), "v2\n").unwrap();
        assert!(
            build_script_external_inputs_changed(
                &pkg_dir,
                &profile_dir,
                &host_profile_dir,
                &dir,
                "HEAD",
                &scripts
            )
            .unwrap(),
            "editing in-package data.txt without rerun-if-changed must mark dirty"
        );
    }
}
