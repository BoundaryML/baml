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
use serde::Deserialize;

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
    native_link::NativeOutputKind,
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
pub(crate) fn tier1_package_impact(
    db: &ProjectDatabase,
    root: SourceRoot,
    pkg_root: &Path,
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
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
        if local_crate_dir_changed(&dir, &home_dir, top, base_commit, is_pkg).unwrap_or(true) {
            return PackageRustImpact::DirtyAll;
        }
    }

    // Check `Cargo.lock` scoped to this package's external Cargo crates.
    if !closure.external_crates.is_empty()
        && scoped_cargo_lock_changed(&home_dir, top, base_commit, &closure.external_crates)
            .unwrap_or(true)
    {
        return PackageRustImpact::DirtyAll;
    }

    // Check `.d` dep-info files in `.baml/rust/target/` for `include_str!` /
    // `include_bytes!` inputs outside the local crate directories, and check
    // Cargo build-script (`build.rs`) `rerun-if-changed` / `rerun-if-env-changed`
    // outputs. If either inventory is missing or unreadable, stay dirty.
    if dep_info_external_inputs_changed(&home_dir, top, base_commit, &closure.local_crate_names)
        .unwrap_or(true)
    {
        return PackageRustImpact::DirtyAll;
    }
    if build_script_external_inputs_changed(
        &home_dir,
        top,
        base_commit,
        &closure.local_build_scripts,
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

    // Sync & compile the head staticlib into the shared `.baml/rust/target/`
    // directory (so the subsequent native test link reuses the fresh archive).
    let Ok(all_packages) = sync_all(db, &[root], &home) else {
        return;
    };
    if all_packages.is_empty() {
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
        &all_packages,
        &all_packages,
        &home,
        NativeOutputKind::Executable,
        &build_cfg,
    ) else {
        return;
    };
    let Some(archive_path) = built.link.archives.first() else {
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
    program_name: &str,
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
            clean_hashes.insert(pkg_key, hashed);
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
    /// `(package_name, canonical_manifest_dir)`.
    local_build_scripts: Vec<(String, PathBuf)>,
    external_crates: BTreeSet<String>,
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
    let cargo = Cargo::find(rust_options).ok()?;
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
        // With `--locked`, do not drop `--locked` and risk rewriting `Cargo.lock`.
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
    let mut external_crates = BTreeSet::new();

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
                    local_dirs.insert(canon.clone());
                    let mut added_target = false;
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
                            local_crate_names.insert(target.name.replace('-', "_"));
                            added_target = true;
                        }
                    }
                    if has_build_script {
                        local_build_scripts.push((pkg.name.clone(), canon));
                    }
                    if !added_target {
                        local_crate_names.insert(pkg.name.replace('-', "_"));
                    }
                }
            } else {
                external_crates.insert(pkg.name.clone());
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
        external_crates,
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
) -> Result<bool> {
    let pathspec = dir.to_string_lossy().into_owned();
    let baml_dir = home_dir.join(".baml");
    let home_lock = home_dir.join(CARGO_LOCK);
    let target_dir = dir.join("target");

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
    let untracked = git_output(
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
) -> Result<BTreeSet<[String; 4]>> {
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
            out.insert([name, get("version"), get("source"), get("checksum")]);
        }
    }
    Ok(out)
}

/// Inspect Cargo `.d` dep-info files in `.baml/rust/target/` for local crates to
/// catch `include_str!` / `include_bytes!` / `cargo:rerun-if-changed` inputs
/// that live outside the crate's own directory.
///
/// Returns `Ok(true)` (conservatively dirty) whenever `.baml/rust/target/` is
/// absent or any local crate lacks a readable `.d` file, because the external
/// input inventory cannot be established without dep-info.
fn dep_info_external_inputs_changed(
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    local_crate_names: &BTreeSet<String>,
) -> Result<bool> {
    if local_crate_names.is_empty() {
        return Ok(false);
    }
    let target = RustDirs::of(home_dir).target();
    if !target.is_dir() {
        return Ok(true);
    }
    let mut seen_crates: HashSet<&str> = HashSet::new();
    let mut extra_paths: BTreeSet<PathBuf> = BTreeSet::new();
    let mut stack = vec![target];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // Skip huge incremental/build dirs; `.d` files live in `<triple>/<profile>/deps/`.
                let name = entry.file_name();
                if name == "incremental" || name == "symbol-hashes" || name == ".fingerprint" {
                    continue;
                }
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "d")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && let Some(matched_crate) = local_crate_names.iter().find(|krate| {
                    stem == krate.as_str()
                        || stem == format!("lib{krate}")
                        || stem.starts_with(&format!("{krate}-"))
                        || stem.starts_with(&format!("lib{krate}-"))
                })
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                seen_crates.insert(matched_crate.as_str());
                for dep in parse_dep_info_paths(&text) {
                    let abs = if dep.is_absolute() {
                        dep
                    } else {
                        home_dir.join(dep)
                    };
                    let Some(resolved) = canonicalize_or_resolve_missing(&abs) else {
                        return Ok(true);
                    };
                    // Verify EVERY discovered `.d` input outside `.baml/` against
                    // `base_commit` (do not skip `.rs` files inside `local_dirs`,
                    // because a gitignored `include!("generated.rs")` is skipped
                    // by `local_crate_dir_changed`).
                    if !resolved.starts_with(home_dir.join(".baml")) {
                        extra_paths.insert(resolved);
                    }
                }
            }
        }
    }
    if seen_crates.len() < local_crate_names.len() {
        return Ok(true);
    }
    for path in extra_paths {
        if !path.starts_with(top) || file_changed_vs_commit(&path, top, base_commit)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Inspect Cargo build-script output files (`<target>/**/build/<pkg>-*/output`)
/// for local crates with a `custom-build` (`build.rs`) target to catch
/// `cargo:rerun-if-changed` / `cargo::rerun-if-changed` inputs outside the
/// local crate directories and `rerun-if-env-changed` dependencies.
///
/// Returns `Ok(true)` (conservatively dirty) whenever `.baml/rust/target/` is
/// absent, any build-script crate has no readable `output` file, any
/// `rerun-if-env-changed` directive is present, or any external watched path
/// changed vs `base_commit` (or lives outside the git repo).
fn build_script_external_inputs_changed(
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    local_build_scripts: &[(String, PathBuf)],
) -> Result<bool> {
    if local_build_scripts.is_empty() {
        return Ok(false);
    }
    let target = RustDirs::of(home_dir).target();
    if !target.is_dir() {
        return Ok(true);
    }

    // Collect build-script stdout files across both Cargo target layouts:
    // - Classic layout: `<target>/**/build/<pkg>-<hash>/output`
    // - New layout (Cargo 1.95+): `<target>/**/build/<pkg>/<hash>/run/stdout`
    // Stored as `(pkg_key, output_file)` where `pkg_key` is either `<pkg>-<hash>`
    // (matched via `matches_cargo_hash_dir`) or exact `<pkg>`.
    let mut build_outputs: Vec<(String, PathBuf, bool)> = Vec::new();
    let mut stack = vec![target];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name();
            if name == "incremental" || name == "symbol-hashes" || name == ".fingerprint" {
                continue;
            }
            if name == "build" {
                let Ok(build_entries) = std::fs::read_dir(&path) else {
                    continue;
                };
                for b_entry in build_entries.flatten() {
                    let b_path = b_entry.path();
                    if !b_path.is_dir() {
                        continue;
                    }
                    let Some(dir_name) = b_entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    // Classic layout: `build/<pkg>-<hash>/output`
                    let classic_output = b_path.join("output");
                    if classic_output.is_file() {
                        build_outputs.push((dir_name.clone(), classic_output, false));
                    }
                    // New layout: `build/<pkg>/<hash>/run/stdout`
                    if let Ok(hash_entries) = std::fs::read_dir(&b_path) {
                        for h_entry in hash_entries.flatten() {
                            let h_path = h_entry.path();
                            if !h_path.is_dir() {
                                continue;
                            }
                            let new_stdout = h_path.join("run/stdout");
                            if new_stdout.is_file() {
                                build_outputs.push((dir_name.clone(), new_stdout, true));
                            }
                        }
                    }
                }
            } else {
                stack.push(path);
            }
        }
    }

    let baml_dir = home_dir.join(".baml");
    let mut extra_paths: BTreeSet<PathBuf> = BTreeSet::new();
    for (pkg_name, manifest_dir) in local_build_scripts {
        let underscored = pkg_name.replace('-', "_");
        let mut found_output = false;
        for (dir_name, output_file, exact_name) in &build_outputs {
            let matched = if *exact_name {
                dir_name == pkg_name || dir_name == &underscored
            } else {
                matches_cargo_hash_dir(dir_name, pkg_name)
                    || matches_cargo_hash_dir(dir_name, &underscored)
            };
            if !matched {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(output_file) else {
                return Ok(true);
            };
            found_output = true;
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
                    return Ok(true);
                }
                if let Some(raw_path) = directive.strip_prefix("rerun-if-changed=") {
                    let raw_path = raw_path.trim();
                    if raw_path.is_empty() {
                        continue;
                    }
                    let p = PathBuf::from(raw_path);
                    let abs = if p.is_absolute() {
                        p
                    } else {
                        manifest_dir.join(p)
                    };
                    let Some(resolved) = canonicalize_or_resolve_missing(&abs) else {
                        return Ok(true);
                    };
                    // Verify EVERY watched path outside `.baml/` directly against
                    // `base_commit`, including deleted paths, in-crate non-Rust
                    // data files, and gitignored `.rs` files.
                    if !resolved.starts_with(&baml_dir) {
                        extra_paths.insert(resolved);
                    }
                }
            }
        }
        if !found_output {
            return Ok(true);
        }
    }

    for path in extra_paths {
        if !path.starts_with(top) || path_changed_vs_commit(&path, top, base_commit)? {
            return Ok(true);
        }
    }
    Ok(false)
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

/// Canonicalize `path` when it exists, or walk components left-to-right
/// canonicalizing every existing prefix BEFORE applying `..` so symlink
/// semantics are preserved (e.g. `app/link/../external.txt` where `link ->
/// ../outside/nested` resolves to `/repo/outside/external.txt`, NOT
/// `/repo/app/external.txt`). Returns `None` (conservatively dirty) if `..`
/// appears after a missing component whose symlink status cannot be determined.
fn canonicalize_or_resolve_missing(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    if let Ok(canon) = dunce::canonicalize(path) {
        return Some(canon);
    }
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
                if cur.exists() {
                    cur = dunce::canonicalize(&cur).ok()?;
                }
                if !cur.pop() {
                    return None;
                }
            }
            Component::Normal(part) => {
                cur.push(part);
                if !in_missing {
                    if cur.exists() {
                        cur = dunce::canonicalize(&cur).ok()?;
                    } else {
                        in_missing = true;
                    }
                }
            }
        }
    }
    Some(cur)
}

fn path_changed_vs_commit(abs_path: &Path, top: &Path, base_commit: &str) -> Result<bool> {
    match std::fs::symlink_metadata(abs_path) {
        Ok(meta) if meta.is_dir() => {
            let Ok(rel) = abs_path.strip_prefix(top) else {
                return Ok(true);
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let diff = git_output(top, &["diff", "--name-only", base_commit, "--", &rel_str])?;
            if !diff.is_empty() {
                return Ok(true);
            }
            // Omit `--exclude-standard` so even gitignored files inside a
            // watched directory conservatively mark the package dirty.
            let untracked = git_output(top, &["ls-files", "--others", "--", &rel_str])?;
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

        // 1. Absent `.baml/rust/target/` must report dirty (`Ok(true)`).
        assert!(
            dep_info_external_inputs_changed(&home, &home, "HEAD", &crates).unwrap(),
            "missing .baml/rust/target must be conservatively dirty"
        );

        // 2. Existing target dir without a `.d` file for `my_pkg` must also report dirty.
        let deps_dir = RustDirs::of(&home)
            .target()
            .join("x86_64-unknown-linux-gnu/debug/deps");
        std::fs::create_dir_all(&deps_dir).unwrap();
        std::fs::write(deps_dir.join("libother_crate-1234.d"), "out: src/lib.rs\n").unwrap();
        assert!(
            dep_info_external_inputs_changed(&home, &home, "HEAD", &crates).unwrap(),
            "missing .d for local crate must be conservatively dirty"
        );

        // 3. Once `my_pkg` has a readable `.d` listing only clean committed files, it is clean.
        std::fs::write(
            deps_dir.join("libmy_pkg-abcd.d"),
            format!("out: {}\n", lib_rs.display()),
        )
        .unwrap();
        assert!(
            !dep_info_external_inputs_changed(&home, &home, "HEAD", &crates).unwrap(),
            "complete dep-info with only clean committed paths should be clean"
        );

        // 4. A gitignored `generated.rs` listed in `.d` (e.g. `include!("generated.rs")`)
        //    must STILL mark dirty because it is not in HEAD!
        let gen_rs = pkg_dir.join("generated.rs");
        std::fs::write(&gen_rs, "pub const VAL: i64 = 1;\n").unwrap();
        std::fs::write(
            deps_dir.join("libmy_pkg-abcd.d"),
            format!("out: {} {}\n", lib_rs.display(), gen_rs.display()),
        )
        .unwrap();
        assert!(
            dep_info_external_inputs_changed(&home, &home, "HEAD", &crates).unwrap(),
            "gitignored generated.rs in dep-info must mark dirty"
        );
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

        let impact =
            tier1_package_impact(&db, root, &dir, &dir, &dir, "HEAD", RustOptions::default());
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

        // 1. Missing `.baml/rust/target/` => conservatively dirty.
        assert!(build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap());

        // 2. Unrelated prefix (`my-app-extra-<hash>`) must NOT satisfy `my-app`.
        let unrelated_dir = RustDirs::of(&pkg_dir)
            .target()
            .join("x86_64-unknown-linux-gnu/debug/build/my-app-extra-0123456789abcdef");
        std::fs::create_dir_all(&unrelated_dir).unwrap();
        std::fs::write(unrelated_dir.join("output"), "").unwrap();
        assert!(build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap());

        // 3. Matching build output watching `../external.txt` and `../ext_dir` is clean on HEAD.
        let build_out_dir = RustDirs::of(&pkg_dir)
            .target()
            .join("x86_64-unknown-linux-gnu/debug/build/my-app-0123456789abcdef");
        std::fs::create_dir_all(&build_out_dir).unwrap();
        let output_file = build_out_dir.join("output");
        std::fs::write(
            &output_file,
            "cargo:rerun-if-changed=../external.txt\ncargo::rerun-if-changed=../ext_dir\n",
        )
        .unwrap();
        assert!(!build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap());

        // 4. Editing `../external.txt` marks dirty.
        std::fs::write(&ext_file, "v2").unwrap();
        assert!(build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap());
        std::fs::write(&ext_file, "v1").unwrap();
        assert!(!build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap());

        // 5. Adding an untracked (or even gitignored!) file inside watched `../ext_dir` marks dirty.
        std::fs::write(dir.join(".gitignore"), "ext_dir/ignored.txt\n").unwrap();
        std::fs::write(ext_dir.join("ignored.txt"), "secret").unwrap();
        assert!(
            build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap(),
            "gitignored file inside watched directory must mark dirty"
        );
        std::fs::remove_file(ext_dir.join("ignored.txt")).unwrap();
        std::fs::remove_file(dir.join(".gitignore")).unwrap();

        // 5b. Deleting watched `../external.txt` must resolve `..` cleanly and mark dirty!
        std::fs::remove_file(&ext_file).unwrap();
        assert!(
            build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap(),
            "deleting watched ../external.txt must mark dirty"
        );
        std::fs::write(&ext_file, "v1").unwrap();

        // 5c. Editing an in-crate non-Rust data file watched by build.rs must mark dirty!
        let local_data = pkg_dir.join("data.txt");
        std::fs::write(&local_data, "local-v1").unwrap();
        git(&["add", "app/data.txt"]);
        git(&["commit", "--quiet", "-m", "add local data"]);
        std::fs::write(&output_file, "cargo:rerun-if-changed=data.txt\n").unwrap();
        assert!(!build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap());
        std::fs::write(&local_data, "local-v2").unwrap();
        assert!(
            build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap(),
            "editing watched in-crate data.txt must mark dirty"
        );

        // 5d. Symlinked deleted watch (`app/link/../ext2.txt` where `link -> ../outside/nested`).
        #[cfg(unix)]
        {
            let outside_nested = dir.join("outside/nested");
            std::fs::create_dir_all(&outside_nested).unwrap();
            let ext2 = dir.join("outside/ext2.txt");
            std::fs::write(&ext2, "sym-v1").unwrap();
            std::os::unix::fs::symlink("../outside/nested", pkg_dir.join("link")).unwrap();
            git(&["add", "outside/ext2.txt", "app/link"]);
            git(&["commit", "--quiet", "-m", "add symlinked watch"]);
            std::fs::write(&output_file, "cargo:rerun-if-changed=link/../ext2.txt\n").unwrap();
            assert!(
                !build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap()
            );
            std::fs::remove_file(&ext2).unwrap();
            assert!(
                build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap(),
                "deleting watched file reached through symlink + `..` must mark dirty"
            );
        }

        // 6. `rerun-if-env-changed` stays conservatively dirty.
        std::fs::write(&output_file, "cargo::rerun-if-env-changed=MY_SECRET\n").unwrap();
        assert!(build_script_external_inputs_changed(&pkg_dir, &dir, "HEAD", &scripts).unwrap());
    }
}
