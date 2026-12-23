//! Tier 1 (Cargo input closure) and Tier 2 (compiled symbol-closure diff)
//! incremental impact analysis for BAML packages with Rust code.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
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
use sha2::{Digest as _, Sha256};

use super::{
    CARGO_LOCK, CARGO_TOML, RustDirs, RustOptions,
    build::build_program_for_discovery,
    cargo::Cargo,
    outside::Home,
    project::{self, RustPackage, home_of, sync_all},
    real_path, resolve_profile,
    symbol_hash::{self, PackageSymbolHashes},
};
use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    reporter::Reporter,
};

/// Context passed into `since` analysis when a native run can perform Tier 2
/// compiled symbol-closure diffing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct RustSinceContext {
    pub(crate) rust: RustOptions,
    pub(crate) target_triple: String,
    /// Whether write-capable Tier 2 preparation (`sync_all` + `build_program`)
    /// is permitted during upfront workspace planning. Disabled for packages
    /// ordered after an earlier `--fail-fast=immediate` runner so a later
    /// package is never synchronized/built before the earlier package runs.
    pub(crate) allow_tier2_build: bool,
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
    tier1_package_impact_with_guard(
        db,
        root,
        pkg_root,
        home_dir,
        top,
        base_commit,
        target_triple,
        rust_options,
    )
    .0
}

/// Like [`tier1_package_impact`], also returning a [`DiscoveryInputGuard`] when
/// a Rust-bearing package is proven [`PackageRustImpact::Clean`] so callers can
/// re-verify that no Rust input changed between analysis and execution.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tier1_package_impact_with_guard(
    db: &ProjectDatabase,
    root: SourceRoot,
    pkg_root: &Path,
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    target_triple: &str,
    rust_options: RustOptions,
) -> (PackageRustImpact, Option<DiscoveryInputGuard>) {
    // 0ms fast path for pure-BAML packages.
    match project::has_rust(db, root) {
        Ok(false) => return (PackageRustImpact::Clean, None),
        Ok(true) => {}
        Err(_) => return (PackageRustImpact::DirtyAll, None),
    }

    let pkg_root = real_path(pkg_root);
    let home_dir = real_path(home_dir);
    let home = Home::new(home_dir.clone());
    let Ok(profile) = resolve_profile(&home, rust_options.rust_profile) else {
        return (PackageRustImpact::DirtyAll, None);
    };

    // 1. Check home-level Cargo workspace / toolchain / config files.
    if home_cargo_config_changed(&home_dir, top, base_commit).unwrap_or(true) {
        return (PackageRustImpact::DirtyAll, None);
    }

    // 2. Discover exact local path crates + transitive external crate names via
    //    `cargo metadata`. If unavailable, conservatively return `DirtyAll`
    //    rather than guessing without the full sibling-path closure.
    let manifest_path = pkg_root.join(CARGO_TOML);
    let Some(closure) = (if manifest_path.is_file() {
        read_cargo_closure(&manifest_path, &home_dir, target_triple, rust_options)
    } else {
        None
    }) else {
        return (PackageRustImpact::DirtyAll, None);
    };

    // Check local path crates (both `pkg_root` and any sibling path crates).
    for local_dir in &closure.local_dirs {
        let Ok(dir) = dunce::canonicalize(local_dir) else {
            return (PackageRustImpact::DirtyAll, None);
        };
        if !dir.starts_with(top) {
            return (PackageRustImpact::DirtyAll, None);
        }
        let is_pkg = dir == pkg_root;
        if local_crate_dir_changed(&dir, &home_dir, top, base_commit, is_pkg, false).unwrap_or(true)
        {
            return (PackageRustImpact::DirtyAll, None);
        }
    }

    // Check `Cargo.lock` scoped to this package's dependency closure (both
    // local and external packages so a local package's lockfile dependency
    // edge changing between two coexisting versions is also detected).
    if !closure.lockfile_packages.is_empty()
        && scoped_cargo_lock_changed(&home_dir, top, base_commit, &closure.lockfile_packages)
            .unwrap_or(true)
    {
        return (PackageRustImpact::DirtyAll, None);
    }

    // 3. Verify content-addressed provenance recorded by a prior native build
    //    for THIS exact `(target_triple, profile, strict, features, sources,
    //    scoped Cargo.lock)` fingerprint, and confirm every `.d` / `build.rs`
    //    watched input still matches both its build-time digest and `base_commit`.
    let Some(cargo_config_fingerprint) = compute_cargo_config_fingerprint(&home_dir, top) else {
        return (PackageRustImpact::DirtyAll, None);
    };
    let Some(fingerprint) = compute_tier1_fingerprint(
        &pkg_root,
        &home_dir,
        top,
        target_triple,
        profile,
        rust_options.strict,
        &closure,
    ) else {
        return (PackageRustImpact::DirtyAll, None);
    };
    let Ok(Some(record)) =
        verify_tier1_provenance_record(&home_dir, top, base_commit, &fingerprint)
    else {
        return (PackageRustImpact::DirtyAll, None);
    };
    let Some(input_stamps) = collect_input_stamps(&pkg_root, &home_dir, top, &closure) else {
        return (PackageRustImpact::DirtyAll, None);
    };
    // Re-check fingerprint after capturing write stamps so an edit during stamp
    // collection cannot produce a mismatched `(fingerprint, input_stamps)` guard.
    if compute_tier1_fingerprint(
        &pkg_root,
        &home_dir,
        top,
        target_triple,
        profile,
        rust_options.strict,
        &closure,
    )
    .as_deref()
        != Some(fingerprint.as_str())
    {
        return (PackageRustImpact::DirtyAll, None);
    }
    let guard = DiscoveryInputGuard {
        pkg_root,
        home_dir,
        top: top.to_path_buf(),
        triple: target_triple.to_owned(),
        profile,
        rust_options,
        cargo_config_fingerprint,
        fingerprint,
        input_stamps,
        record,
        link_check: None,
    };

    (PackageRustImpact::Clean, Some(guard))
}

/// Attempt to narrow any [`PackageRustImpact::DirtyAll`] packages in `impact`
/// using Tier 2 compiled symbol-closure hashing against the cached snapshot for
/// `base_commit`.
///
/// Only narrows packages whose Rust inputs and watched files were verified
/// unchanged across the discovery Cargo build, and returns the corresponding
/// [`DiscoveryInputGuard`]s so the runner can re-check freshness right before
/// applying the narrowed selection.
pub(crate) fn narrow_with_tier2(
    db: &ProjectDatabase,
    root: SourceRoot,
    top: &Path,
    base_commit: &str,
    ctx: &RustSinceContext,
    impact: &mut RustImpact,
) -> Vec<DiscoveryInputGuard> {
    narrow_with_tier2_roots(db, &[root], top, base_commit, ctx, impact)
        .into_values()
        .flatten()
        .collect()
}

/// Workspace-level Tier 2 narrowing: groups consumer `roots` by their own
/// `Home` so `sync_all` + `build_program` runs at most once per consumer home
/// and outside path dependencies always remain read-only.
///
/// Only narrows packages whose discovery program's Rust inputs and watched
/// files (including baseline siblings) were verified unchanged across the
/// discovery Cargo build, returning all [`DiscoveryInputGuard`]s for each
/// narrowed [`SourceRoot`]'s discovery program.
pub(crate) fn narrow_with_tier2_roots(
    db: &ProjectDatabase,
    roots: &[SourceRoot],
    top: &Path,
    base_commit: &str,
    ctx: &RustSinceContext,
    impact: &mut RustImpact,
) -> HashMap<SourceRoot, Vec<DiscoveryInputGuard>> {
    let mut guards = HashMap::new();
    let dirty_roots: HashSet<SourceRoot> = impact
        .packages
        .iter()
        .filter_map(|(&sr, pkg_impact)| {
            matches!(pkg_impact, PackageRustImpact::DirtyAll).then_some(sr)
        })
        .collect();
    if dirty_roots.is_empty() || roots.is_empty() {
        return guards;
    }

    // Group target consumer `roots` by their own workspace `Home` (NEVER by a
    // foreign path dependency's `Home`), preserving read-only treatment of
    // outside dependencies during planning.
    let mut targets_by_home: BTreeMap<PathBuf, (Home, Vec<SourceRoot>)> = BTreeMap::new();
    for &root in roots {
        let home = home_of(db, root);
        targets_by_home
            .entry(home.dir.clone())
            .or_insert_with(|| (home, Vec::new()))
            .1
            .push(root);
    }

    // Track which dirty roots are visible from each consumer home. If a dirty
    // root is shared across multiple distinct consumer homes in the same group,
    // keep it conservatively `DirtyAll` so one home's snapshot never narrows
    // another home's build.
    let mut dirty_per_home: Vec<(Home, Vec<SourceRoot>, Vec<SourceRoot>)> = Vec::new();
    let mut dirty_home_count: HashMap<SourceRoot, usize> = HashMap::new();
    for (_home_dir, (home, target_roots)) in targets_by_home {
        let mut visible_dirty: Vec<SourceRoot> = Vec::new();
        let mut seen = HashSet::new();
        for &target in &target_roots {
            for &sr in visible_packages(db, target) {
                if dirty_roots.contains(&sr) && seen.insert(sr) {
                    visible_dirty.push(sr);
                    *dirty_home_count.entry(sr).or_default() += 1;
                }
            }
        }
        if !visible_dirty.is_empty() {
            dirty_per_home.push((home, target_roots, visible_dirty));
        }
    }
    for (home, target_roots, home_dirty) in dirty_per_home {
        let Ok(profile) = resolve_profile(&home, ctx.rust.rust_profile) else {
            continue;
        };
        let Some(cargo_config_fingerprint) = compute_cargo_config_fingerprint(&home.dir, top)
        else {
            continue;
        };
        let Some(base_snap) = symbol_hash::load_snapshot(
            &home.dir,
            &ctx.target_triple,
            profile.as_str(),
            ctx.rust.strict,
            &cargo_config_fingerprint,
            base_commit,
        ) else {
            continue;
        };

        struct Tier2Candidate {
            root: SourceRoot,
            pkg_dir: PathBuf,
            pkg_key: String,
            connectors: Vec<(String, String)>,
        }

        let mut candidates: Vec<Tier2Candidate> = Vec::new();
        for sr in home_dirty {
            if dirty_home_count.get(&sr).copied().unwrap_or(0) > 1 {
                continue;
            }
            let Ok(pkg_dir) = dunce::canonicalize(db.root_directory(sr)) else {
                continue;
            };
            let Some(pkg_key) = repo_rel_key(top, &pkg_dir) else {
                continue;
            };
            if !base_snap.has_package(&pkg_key) {
                continue;
            }
            let connectors = package_connectors(db, sr, &home.dir);
            if connectors.is_empty() {
                continue;
            }
            candidates.push(Tier2Candidate {
                root: sr,
                pkg_dir,
                pkg_key,
                connectors,
            });
        }
        if candidates.is_empty() {
            continue;
        }

        let mut visible_by_key: HashMap<String, SourceRoot> = HashMap::new();
        for &target in &target_roots {
            for &sr in visible_packages(db, target) {
                if sr.kind(db) == SourceRootKind::Stdlib {
                    continue;
                }
                if let Ok(dir) = dunce::canonicalize(db.root_directory(sr))
                    && let Some(key) = repo_rel_key(top, &dir)
                {
                    visible_by_key.insert(key, sr);
                }
            }
        }
        let candidate_keys: Vec<&str> = candidates.iter().map(|c| c.pkg_key.as_str()).collect();
        let build_roots: Vec<SourceRoot> = base_snap
            .matching_program_siblings(&candidate_keys)
            .and_then(|siblings| {
                siblings
                    .iter()
                    .map(|k| visible_by_key.get(k).copied())
                    .collect::<Option<Vec<_>>>()
            })
            .unwrap_or_else(|| candidates.iter().map(|c| c.root).collect());
        let build_dirs: HashSet<PathBuf> = build_roots
            .iter()
            .filter_map(|&sr| dunce::canonicalize(db.root_directory(sr)).ok())
            .collect();
        // Acquire the workspace build lock BEFORE `sync_all` so Tier 2 discovery
        // never rewrites `.baml/rust/generated/` while a concurrent ordinary
        // native build is running Cargo. Strict lock order: `build_lock` -> `.baml/rust/lock`.
        let Ok((build_lock, build_locked)) = super::build::lock_workspace_build(&home.dir) else {
            continue;
        };
        let Ok(all_packages) = sync_all(db, &build_roots, &home) else {
            continue;
        };
        let direct_packages: Vec<RustPackage> = all_packages
            .iter()
            .filter(|pkg| {
                dunce::canonicalize(&pkg.dir)
                    .ok()
                    .is_some_and(|d| build_dirs.contains(&d))
            })
            .cloned()
            .collect();
        if direct_packages.is_empty() {
            continue;
        }
        let quiet_reporter = Reporter::new();
        // Keep Tier 2 discovery builds strictly locked and offline so test
        // selection never mutates `Cargo.lock`, installs rustup toolchains, or
        // fetches from the network before the runner decides Rust is needed.
        let build_cfg = NativeBuildConfig {
            target_triple: &ctx.target_triple,
            profile: NativeBuildProfile::Dev,
            opt_level: baml_bcu::mir::OptLevel::Zero,
            runtime_lib: None,
            std_lib_dir: None,
            rust: RustOptions {
                locked: true,
                offline: true,
                ..ctx.rust
            },
            reporter: &quiet_reporter,
        };
        let Ok(built) = build_program_for_discovery(
            &direct_packages,
            &all_packages,
            &home,
            &build_cfg,
            build_lock,
            build_locked,
        ) else {
            continue;
        };
        // When workspace-wide Cargo feature sharing is disabled and multiple Rust
        // packages exist, compiling only `&direct_packages` here can unify a
        // different dependency feature set than the full native test runner. Leave
        // Tier 1 `DirtyAll` intact rather than narrowing against a potentially
        // different feature configuration.
        if !built.shared_features && (base_snap.packages.len() > 1 || all_packages.len() > 1) {
            continue;
        }
        let Some(archive_bytes) = built.archive_bytes.as_deref() else {
            continue;
        };
        let Some(link_fingerprint) = built.link_fingerprint.as_deref() else {
            continue;
        };
        let Some(runtime_member_prefixes) = built.runtime_member_prefixes.as_ref() else {
            continue;
        };

        // Require EVERY package compiled into the discovery program (both
        // candidates and any baseline siblings included to reproduce
        // program-wide link inputs / Linux constructors) to have a verified
        // discovery guard matching the exact configuration identity that
        // selected `base_snap`.
        let all_direct_verified = direct_packages.iter().all(|pkg| {
            let pkg_dir = real_path(&pkg.dir);
            built.discovery_guards.get(&pkg_dir).is_some_and(|guard| {
                guard.cargo_config_fingerprint == cargo_config_fingerprint
                    && guard.profile == profile
                    && guard.triple == ctx.target_triple
                    && guard.rust_options.strict == ctx.rust.strict
            })
        });
        if !all_direct_verified {
            continue;
        }
        let program_guards: Vec<DiscoveryInputGuard> =
            built.discovery_guards.values().cloned().collect();

        for Tier2Candidate {
            root: sr,
            pkg_dir,
            pkg_key,
            connectors,
        } in candidates
        {
            if !built.discovery_guards.contains_key(&pkg_dir) {
                continue;
            }
            let Some(base_pkg) = base_snap.package_hashes_for(&pkg_key, &built.program_name) else {
                continue;
            };
            let Ok(head_pkg) = symbol_hash::hash_archive_bytes(
                archive_bytes,
                &built.program_name,
                &connectors,
                runtime_member_prefixes,
            ) else {
                continue;
            };
            let head_pkg =
                head_pkg.with_build_context(built.shared_features, link_fingerprint.to_owned());
            let narrowed = symbol_hash::diff_package_hashes(base_pkg, &head_pkg);
            if narrowed != PackageRustImpact::DirtyAll {
                guards.insert(sr, program_guards.clone());
            }
            impact.packages.insert(sr, narrowed);
        }
    }
    guards
}

/// Verified configuration and clean-`HEAD` identity captured under the
/// workspace build lock alongside the staticlib archive bytes. Carrying the
/// exact commit, target triple, profile, strictness, and Cargo configuration
/// fingerprint through baseline publication guarantees an archive can never be
/// published under a later Cargo configuration's snapshot key.
pub(crate) struct VerifiedHeadBuild {
    pub(crate) commit: String,
    pub(crate) target_triple: String,
    pub(crate) profile: baml_db::manifest::RustProfile,
    pub(crate) strict: bool,
    pub(crate) cargo_config_fingerprint: String,
    pub(crate) packages: BTreeSet<PathBuf>,
}

/// Best-effort persistence of Tier 2 symbol-closure hashes after a native Rust
/// staticlib build completes. Only records packages whose Rust inputs and
/// watched files were verified identical to git `HEAD` BOTH before Cargo
/// started and after Cargo finished, so uncommitted or concurrent edits never
/// pollute `HEAD`'s cache.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_clean_symbol_hashes(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &Home,
    packages: &[RustPackage],
    archive_bytes: &[u8],
    link_fingerprint: &str,
    runtime_member_prefixes: &BTreeSet<String>,
    program_name: &str,
    shared_features: bool,
    verified_head: Option<&VerifiedHeadBuild>,
    target_triple: &str,
    rust_options: RustOptions,
) {
    if packages.is_empty() || archive_bytes.is_empty() {
        return;
    }
    let Some(verified) = verified_head else {
        return;
    };
    if verified.packages.is_empty()
        || verified.target_triple != target_triple
        || verified.strict != rust_options.strict
    {
        return;
    }
    let Some((top, head_commit)) = resolve_git_head(&home.dir) else {
        return;
    };
    if head_commit != verified.commit {
        return;
    }
    let Ok(profile) = resolve_profile(home, rust_options.rust_profile) else {
        return;
    };
    if profile != verified.profile {
        return;
    }
    let Some(cargo_config_fingerprint) = compute_cargo_config_fingerprint(&home.dir, &top) else {
        return;
    };
    if cargo_config_fingerprint != verified.cargo_config_fingerprint {
        return;
    }
    let Some(dirty_files) = collect_git_dirty_files(&top, &home.dir, &verified.commit) else {
        return;
    };
    let ws_manifest = home.dir.join(baml_db::BAML_WORKSPACE_TOML);
    if dirty_files.contains(&ws_manifest)
        || file_changed_vs_commit(&ws_manifest, &top, &verified.commit).unwrap_or(true)
    {
        return;
    }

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

    // Every package compiled into the shared staticlib archive must be verified
    // clean at `verified.commit` (both Rust inputs AND loaded BAML view) before
    // publishing any HEAD baseline, so an unverified sibling's uncommitted
    // constructor (`#[ctor]` / `.init_array`) cannot contaminate `init_hash`.
    let mut clean_hashes: BTreeMap<String, PackageSymbolHashes> = BTreeMap::new();
    for pkg in packages {
        let Ok(pkg_dir) = dunce::canonicalize(&pkg.dir) else {
            return;
        };
        if !verified.packages.contains(&pkg_dir) {
            return;
        }
        let Some(&sr) = root_by_dir.get(&pkg_dir) else {
            return;
        };
        let Some(pkg_key) = repo_rel_key(&top, &pkg_dir) else {
            return;
        };
        // Prove the loaded BAML view for `sr` and all of its visible BAML
        // dependencies matches `verified.commit` (no uncommitted `.baml` or
        // `baml.toml` edits, and in-memory `db` files match disk) so connector
        // crates generated from modified BAML are never published under HEAD.
        if !baml_view_clean_at_commit(db, sr, &top, &verified.commit, &dirty_files) {
            return;
        }
        // Only cache clean HEAD hashes.
        if tier1_package_impact(
            db,
            sr,
            &pkg_dir,
            &home.dir,
            &top,
            &verified.commit,
            &verified.target_triple,
            rust_options,
        ) != PackageRustImpact::Clean
        {
            return;
        }
        let connectors = package_connectors(db, sr, &home.dir);
        if connectors.is_empty() {
            continue;
        }
        if let Ok(hashed) = symbol_hash::hash_archive_bytes(
            archive_bytes,
            program_name,
            &connectors,
            runtime_member_prefixes,
        ) {
            clean_hashes.insert(
                pkg_key,
                hashed.with_build_context(shared_features, link_fingerprint.to_owned()),
            );
        }
    }
    if clean_hashes.is_empty() {
        return;
    }

    let _ = symbol_hash::save_snapshot(
        &home.dir,
        &verified.target_triple,
        verified.profile.as_str(),
        verified.strict,
        &verified.cargo_config_fingerprint,
        &verified.commit,
        clean_hashes,
    );
}

/// Returns `true` iff every non-stdlib package visible from `root` lives inside
/// `top`, has no hidden index flags or dirty `.baml` / `baml.toml` /
/// `baml.workspace.toml` files in `dirty_files`, has manifest files byte-for-byte
/// equal to `commit`, and has every loaded in-memory `db` file byte-for-byte
/// identical to BOTH disk and the raw git blob at `commit` (immune to git clean
/// filters; skips non-existent in-memory synthetic test drivers).
fn baml_view_clean_at_commit(
    db: &ProjectDatabase,
    root: SourceRoot,
    top: &Path,
    commit: &str,
    dirty_files: &BTreeSet<PathBuf>,
) -> bool {
    for &sr in visible_packages(db, root) {
        if sr.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        let Ok(dir) = dunce::canonicalize(db.root_directory(sr)) else {
            return false;
        };
        if !dir.starts_with(top) {
            return false;
        }
        let Some(rel_dir) = repo_rel_key(top, &dir) else {
            return false;
        };
        if has_hidden_index_flags(top, if rel_dir.is_empty() { "." } else { &rel_dir })
            .unwrap_or(true)
        {
            return false;
        }
        let crate_target = dir.join("target");
        let baml_dir = dir.join(".baml");
        let has_dirty_baml = dirty_files.iter().any(|d| {
            if !d.starts_with(&dir) || d.starts_with(&crate_target) || d.starts_with(&baml_dir) {
                return false;
            }
            d.extension().is_some_and(|e| e == "baml")
                || d.file_name()
                    .is_some_and(|n| n == baml_db::BAML_TOML || n == baml_db::BAML_WORKSPACE_TOML)
        });
        if has_dirty_baml {
            return false;
        }
        for manifest_name in [baml_db::BAML_TOML, baml_db::BAML_WORKSPACE_TOML] {
            if file_changed_vs_commit(&dir.join(manifest_name), top, commit).unwrap_or(true) {
                return false;
            }
        }
        for &file in sr.files(db) {
            let raw = Path::new(file.path(db).as_str());
            let abs = if raw.is_absolute() {
                raw.to_path_buf()
            } else {
                dir.join(raw)
            };
            let is_synthetic_driver = abs.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("__baml_native_test_driver__")
                    || n.starts_with("__baml_workspace_test_driver__")
            });
            if is_synthetic_driver && !abs.exists() {
                continue;
            }
            let Some(resolved) = canonicalize_or_resolve_missing(&abs, top) else {
                return false;
            };
            if !resolved.starts_with(top) {
                return false;
            }
            let loaded_bytes = file.text(db).as_bytes();
            if std::fs::read(&resolved).ok().as_deref() != Some(loaded_bytes) {
                return false;
            }
            let Ok(Some(commit_bytes)) = git_blob_single(top, commit, &resolved) else {
                return false;
            };
            if commit_bytes.as_slice() != loaded_bytes {
                return false;
            }
        }
    }
    true
}

// ── Cargo metadata & closure helpers ─────────────────────────────────────────

struct CargoClosure {
    local_dirs: BTreeSet<PathBuf>,
    /// Canonical directories of resolved SDK crates (`baml_native_rt` and its
    /// reachable sibling path crates inside the SDK boundary). Excluded from
    /// git-repo containment checks so external SDK installs work, while still
    /// content-hashed and write-stamped in Tier 1 provenance and discovery
    /// guards so in-place edits to mutable SDK checkouts (`BAML_RUST_SDK_DIR`
    /// or repo checkouts) always invalidate pruning.
    sdk_dirs: BTreeSet<PathBuf>,
    /// Library / proc-macro crate names of packages in `sdk_dirs`, checked via
    /// `.d` dep-info so an edited checkout SDK reading out-of-tree files via
    /// `include_str!` / `include_bytes!` or env vars refuses provenance.
    sdk_crate_names: BTreeSet<String>,
    /// Any SDK package in `sdk_dirs` declaring a `custom-build` (`build.rs`)
    /// target (non-empty refuses provenance conservatively).
    sdk_build_scripts: Vec<String>,
    local_crate_names: BTreeSet<String>,
    /// Local user crates that declare a `custom-build` (`build.rs`) target:
    /// `(package_name, target_crate_names, canonical_manifest_dir)`.
    local_build_scripts: Vec<(String, Vec<String>, PathBuf)>,
    /// All Cargo package names (both local user packages and external crates)
    /// in this package's dependency closure, used to scope `Cargo.lock` diffs.
    lockfile_packages: BTreeSet<String>,
    /// Resolved Cargo features per package ID in this closure (used to detect
    /// workspace feature-unification differences in content-addressed provenance).
    resolved_features: BTreeMap<String, BTreeSet<String>>,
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
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    deps: Vec<CargoResolveDep>,
    #[serde(default)]
    features: Vec<String>,
}

#[derive(Deserialize)]
struct CargoResolveDep {
    pkg: String,
    #[serde(default)]
    dep_kinds: Vec<CargoDepKind>,
}

#[derive(Deserialize)]
struct CargoDepKind {
    kind: Option<String>,
}

impl CargoResolveNode {
    /// Returns dependency package IDs active for `cargo rustc --lib` (normal
    /// and build dependencies, excluding dev-only edges).
    fn non_dev_dependencies(&self) -> Vec<&str> {
        if self.deps.is_empty() {
            return self.dependencies.iter().map(String::as_str).collect();
        }
        self.deps
            .iter()
            .filter(|dep| {
                dep.dep_kinds.is_empty()
                    || dep
                        .dep_kinds
                        .iter()
                        .any(|dk| dk.kind.as_deref() != Some("dev"))
            })
            .map(|dep| dep.pkg.as_str())
            .collect()
    }
}

fn read_cargo_closure(
    manifest_path: &Path,
    home_dir: &Path,
    target_triple: &str,
    rust_options: RustOptions,
) -> Option<CargoClosure> {
    let mut closure =
        read_cargo_closure_for_platform(manifest_path, home_dir, target_triple, rust_options)?;
    // When cross-compiling (`target_triple != host`), proc-macro crates and
    // build scripts execute on the host and can depend on host-only
    // `[target.'cfg(...)'.dependencies]` that `--filter-platform <target>`
    // omits. Union the host platform's closure so cross-target provenance
    // certification never misses edits to host-compiled proc-macro helpers.
    let host_triple = crate::native_link::host_target_triple();
    if target_triple != host_triple {
        let host_closure =
            read_cargo_closure_for_platform(manifest_path, home_dir, &host_triple, rust_options)?;
        closure.local_dirs.extend(host_closure.local_dirs);
        closure.sdk_dirs.extend(host_closure.sdk_dirs);
        closure.sdk_crate_names.extend(host_closure.sdk_crate_names);
        for bs in host_closure.sdk_build_scripts {
            if !closure.sdk_build_scripts.contains(&bs) {
                closure.sdk_build_scripts.push(bs);
            }
        }
        closure
            .local_crate_names
            .extend(host_closure.local_crate_names);
        for bs in host_closure.local_build_scripts {
            if !closure.local_build_scripts.contains(&bs) {
                closure.local_build_scripts.push(bs);
            }
        }
        closure
            .lockfile_packages
            .extend(host_closure.lockfile_packages);
        for (id, feats) in host_closure.resolved_features {
            closure
                .resolved_features
                .entry(id)
                .or_default()
                .extend(feats);
        }
    }
    Some(closure)
}

fn read_cargo_closure_for_platform(
    manifest_path: &Path,
    home_dir: &Path,
    platform_triple: &str,
    rust_options: RustOptions,
) -> Option<CargoClosure> {
    // Always keep Cargo discovery strictly read-only (`offline: true`,
    // `locked: true`, `--locked --offline`): never install toolchains via
    // rustup, never mutate `Cargo.lock`, and never hit the network during
    // incremental discovery. Filter to `platform_triple` so cross-platform
    // workspaces (e.g. `winit`/`wgpu` with Linux/Windows/Android deps in
    // `Cargo.lock`) do not fail offline trying to fetch crates for other OSes
    // that `cargo rustc --target <triple>` never downloaded. If metadata cannot
    // be read cleanly, return `None` so Tier 1 stays conservatively `DirtyAll`.
    let find_opts = RustOptions {
        offline: true,
        locked: true,
        ..rust_options
    };
    let cargo = Cargo::find(find_opts).ok()?;
    let mut cmd = cargo.command(home_dir);
    cmd.args([
        "metadata",
        "--format-version",
        "1",
        "--filter-platform",
        platform_triple,
        "--manifest-path",
    ])
    .arg(manifest_path)
    .args(["--locked", "--offline"]);
    let output = cmd.output().ok().filter(|o| o.status.success())?;

    let meta: CargoMetadata = serde_json::from_slice(&output.stdout).ok()?;
    let resolve = meta.resolve?;
    let pkg_by_id: HashMap<&str, &CargoPackage> =
        meta.packages.iter().map(|p| (p.id.as_str(), p)).collect();
    let deps_by_id: HashMap<&str, Vec<&str>> = resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.non_dev_dependencies()))
        .collect();
    let features_by_id: HashMap<&str, &[String]> = resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.features.as_slice()))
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
    let sdk_pkg_ids = collect_sdk_package_ids(&pkg_by_id, &deps_by_id, sdk_dir.as_deref());
    let mut visited: HashSet<&str> = HashSet::new();
    let mut stack: Vec<&str> = vec![root_pkg.id.as_str()];
    let mut local_dirs = BTreeSet::new();
    let mut sdk_dirs = BTreeSet::new();
    let mut sdk_crate_names = BTreeSet::new();
    let mut sdk_build_scripts = Vec::new();
    let mut local_crate_names = BTreeSet::new();
    let mut local_build_scripts = Vec::new();
    let mut lockfile_packages = BTreeSet::new();
    let mut resolved_features: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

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
                    // pure functions of `.baml` files, and the BAML Rust SDK
                    // (`baml_native_rt` plus its sibling path crates inside the
                    // SDK installation boundary) is pinned by
                    // `baml_version::CANONICAL_VERSION` (already in
                    // `ImpactSnapshot.toolchain`). Exclude their directories
                    // from user-source checks, while still traversing their
                    // dependency edges and tracking resolved features/lockfile
                    // dependencies (e.g. `serde` pulled in via `baml_native_rt`).
                    let is_generated = generated_dir
                        .as_ref()
                        .is_some_and(|gen_dir| canon.starts_with(gen_dir));
                    let is_sdk = sdk_pkg_ids.contains(id);
                    if let Some(feats) = features_by_id.get(id) {
                        resolved_features
                            .entry(id.to_owned())
                            .or_default()
                            .extend(feats.iter().cloned());
                    }
                    if is_sdk {
                        lockfile_packages.insert(pkg.name.clone());
                        sdk_dirs.insert(canon.clone());
                        let mut found_lib = false;
                        for target in &pkg.targets {
                            if target.kind.iter().any(|k| k == "custom-build") {
                                sdk_build_scripts.push(pkg.name.clone());
                            }
                            if target.kind.iter().any(|k| {
                                matches!(
                                    k.as_str(),
                                    "lib"
                                        | "rlib"
                                        | "cdylib"
                                        | "staticlib"
                                        | "dylib"
                                        | "proc-macro"
                                )
                            }) {
                                sdk_crate_names.insert(target.name.replace('-', "_"));
                                found_lib = true;
                            }
                        }
                        if !found_lib {
                            sdk_crate_names.insert(pkg.name.replace('-', "_"));
                        }
                    }
                    if !is_generated && !is_sdk {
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
                                    "lib"
                                        | "rlib"
                                        | "cdylib"
                                        | "staticlib"
                                        | "dylib"
                                        | "proc-macro"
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
                }
            } else {
                lockfile_packages.insert(pkg.name.clone());
                if let Some(feats) = features_by_id.get(id) {
                    resolved_features
                        .entry(id.to_owned())
                        .or_default()
                        .extend(feats.iter().cloned());
                }
            }
        }
        if let Some(deps) = deps_by_id.get(id) {
            for &dep in deps {
                stack.push(dep);
            }
        }
    }

    Some(CargoClosure {
        local_dirs,
        sdk_dirs,
        sdk_crate_names,
        sdk_build_scripts,
        local_crate_names,
        local_build_scripts,
        lockfile_packages,
        resolved_features,
    })
}

/// Identifies `baml_native_rt` and its pinned sibling path crates inside the
/// resolved SDK boundary (`sdk_dir.parent()`), reachable from `baml_native_rt`
/// along path-dependency edges. Unrelated user path dependencies outside the
/// project repository are never reached from `baml_native_rt` and therefore
/// remain in `local_dirs` to trigger conservative fallback.
fn collect_sdk_package_ids<'a>(
    pkg_by_id: &HashMap<&'a str, &'a CargoPackage>,
    deps_by_id: &HashMap<&'a str, Vec<&'a str>>,
    sdk_dir: Option<&Path>,
) -> HashSet<&'a str> {
    let mut sdk_ids = HashSet::new();
    let Some(sdk_dir) = sdk_dir else {
        return sdk_ids;
    };
    let sdk_root = sdk_dir.parent().unwrap_or(sdk_dir);
    let mut queue: Vec<&'a str> = Vec::new();
    for (&id, pkg) in pkg_by_id {
        if pkg.source.is_none()
            && let Some(parent) = pkg.manifest_path.parent()
        {
            let canon = dunce::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            if canon.starts_with(sdk_dir) && sdk_ids.insert(id) {
                queue.push(id);
            }
        }
    }
    while let Some(id) = queue.pop() {
        let Some(deps) = deps_by_id.get(id) else {
            continue;
        };
        for &dep in deps {
            if sdk_ids.contains(dep) {
                continue;
            }
            if let Some(pkg) = pkg_by_id.get(dep)
                && pkg.source.is_none()
                && let Some(parent) = pkg.manifest_path.parent()
            {
                let canon = dunce::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
                if canon.starts_with(sdk_root) && sdk_ids.insert(dep) {
                    queue.push(dep);
                }
            }
        }
    }
    sdk_ids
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

const TIER1_INPUTS_DIR: &str = "tier1-inputs";

/// Content-addressed Tier 1 provenance record stored at
/// `.baml/rust/target/tier1-inputs/<fingerprint>.json`.
///
/// The filename `<fingerprint>` is the SHA-256 of the exact build
/// configuration (`target_triple`, `profile`, `strict`, `RUSTFLAGS` /
/// `CARGO_ENCODED_RUSTFLAGS`), workspace Cargo/toolchain configs, scoped
/// `Cargo.lock` entries, resolved Cargo feature sets, and all local crate
/// source files in the package's Cargo closure.
///
/// A record is written ONLY after a workspace-unified native executable build
/// succeeds with complete `.d` and `build.rs` stdout coverage and zero
/// unverifiable ambient environment variable dependencies. Because records are
/// immutable and content-addressed, stale artifacts from earlier commits,
/// interrupted builds, or mismatched configurations (such as `baml check --rust`
/// or different Cargo features) can never satisfy discovery.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Tier1InputRecord {
    /// Every external `.d` / `build.rs` `rerun-if-changed=` path outside `.baml/`
    /// mapped to its SHA-256 content digest at build time.
    #[serde(default)]
    watched_paths: BTreeMap<PathBuf, String>,
    /// Every `manifest_dir` whose `build.rs` emitted no `rerun-if-changed=`
    /// directive, mapped to the SHA-256 digest of all non-`.baml`/non-`target`
    /// files in that directory at build time.
    #[serde(default)]
    default_tracked_dirs: BTreeMap<PathBuf, String>,
}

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

fn sha256_hex(hasher: Sha256) -> String {
    let mut out = String::with_capacity(64);
    for b in hasher.finalize() {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hash_optional_file(hasher: &mut Sha256, label: &str, path: &Path) -> Option<()> {
    hasher.update(label.as_bytes());
    hasher.update([0]);
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => return None,
        Ok(meta) if meta.is_file() => {
            let bytes = std::fs::read(path).ok()?;
            hasher.update(b"file\0");
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
        Ok(_) => return None,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            hasher.update(b"missing\0");
        }
        Err(_) => return None,
    }
    Some(())
}

/// Hash every file inside `root_dir` in deterministic sorted order.
/// Rejects symlinks (when `only_rust_managed` is `true`, rejects symlinked
/// directories and Rust-managed files; otherwise rejects all symlinks).
///
/// `skip_target` is `true` for ordinary local-crate scans (to skip Cargo's
/// `target/` build output directory) and `false` for explicit `rerun-if-changed`
/// directory watches (where a subdirectory named `target` may hold real inputs).
fn hash_dir_tree(
    hasher: &mut Sha256,
    root_dir: &Path,
    home_dir: &Path,
    only_rust_managed: bool,
    skip_home_lock: bool,
    skip_target: bool,
) -> Option<()> {
    let baml_dir = home_dir.join(".baml");
    let home_lock = home_dir.join(CARGO_LOCK);
    let target_dir = root_dir.join("target");
    let mut stack = vec![root_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .ok()?
            .collect::<std::io::Result<Vec<_>>>()
            .ok()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            if path == baml_dir
                || (skip_target && path == target_dir)
                || (skip_home_lock && path == home_lock)
            {
                continue;
            }
            let ft = entry.file_type().ok()?;
            if ft.is_symlink() {
                if !only_rust_managed || is_rust_managed_file(root_dir, &path) || path.is_dir() {
                    return None;
                }
                continue;
            }
            if ft.is_dir() {
                if !only_rust_managed {
                    let rel = path.strip_prefix(root_dir).ok()?;
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    hasher.update(b"D\0");
                    hasher.update(rel_str.as_bytes());
                    hasher.update([0]);
                }
                stack.push(path);
            } else if ft.is_file() {
                if only_rust_managed && !is_rust_managed_file(root_dir, &path) {
                    continue;
                }
                let rel = path.strip_prefix(root_dir).ok()?;
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let bytes = std::fs::read(&path).ok()?;
                hasher.update(b"F\0");
                hasher.update(rel_str.as_bytes());
                hasher.update([0]);
                hasher.update((bytes.len() as u64).to_le_bytes());
                hasher.update(&bytes);
                hasher.update([0]);
            }
        }
    }
    Some(())
}

fn hash_watched_path(path: &Path, home_dir: &Path, skip_target: bool) -> Option<String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => None,
        Ok(meta) if meta.is_file() => {
            let bytes = std::fs::read(path).ok()?;
            let mut hasher = Sha256::new();
            hasher.update(b"file\0");
            hasher.update(&bytes);
            Some(format!("file:{}", sha256_hex(hasher)))
        }
        Ok(meta) if meta.is_dir() => {
            let mut hasher = Sha256::new();
            hasher.update(b"dir-v2\0");
            hash_dir_tree(&mut hasher, path, home_dir, false, false, skip_target)?;
            Some(format!("dir-v2:{}", sha256_hex(hasher)))
        }
        Ok(_) => None,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some("missing".to_owned()),
        Err(_) => None,
    }
}

/// Resolve `$CARGO_HOME` if set (rejecting relative paths, which Cargo resolves
/// against `program.dir` rather than the caller's cwd), or default to
/// `$HOME/.cargo` / `$USERPROFILE/.cargo`.
fn resolve_cargo_home_dir() -> Option<PathBuf> {
    if let Some(val) = baml_env::os_var("CARGO_HOME") {
        let p = PathBuf::from(val);
        if !p.is_absolute() {
            return None;
        }
        Some(p)
    } else {
        baml_env::os_var("HOME")
            .or_else(|| baml_env::os_var("USERPROFILE"))
            .map(|h| PathBuf::from(h).join(".cargo"))
    }
}

/// Content digest of a package's generated `baml_<pkg>` and `connectors_<pkg>`
/// crates under `.baml/rust/generated/`. Captured under `.baml/rust/lock` in
/// `sync`/`sync_outside` and re-verified under the same lock in
/// `build_program_inner` before and after Cargo runs so concurrent BAML
/// invocations cannot swap generated sources beneath a certified build.
pub(super) fn hash_package_generated_crates(pkg: &RustPackage) -> Option<String> {
    let mut hasher = Sha256::new();
    hasher.update(b"baml-generated-crates-v1\0");
    for (label, dir) in [("types", pkg.types()), ("connectors", pkg.connectors())] {
        let canon = dunce::canonicalize(&dir).ok()?;
        hasher.update(label.as_bytes());
        hasher.update([0]);
        hash_dir_tree(&mut hasher, &canon, &pkg.home, false, false, true)?;
    }
    Some(sha256_hex(hasher))
}

/// Collect `baml_native_rt` and its reachable sibling path crates inside the
/// resolved SDK boundary (`sdk_dir.parent()`) by inspecting `Cargo.toml`
/// `[dependencies]` / `[build-dependencies]` (including `[workspace.dependencies]`
/// when resolved from a repo checkout). Used by `compute_cargo_config_fingerprint`
/// so in-place edits to a mutable SDK checkout (`BAML_RUST_SDK_DIR` or repo
/// checkout) invalidate BOTH Tier 1 provenance and Tier 2 snapshot baselines.
fn resolve_sdk_crate_dirs(sdk_dir: &Path) -> Option<BTreeSet<PathBuf>> {
    let sdk_dir = dunce::canonicalize(sdk_dir).ok()?;
    let sdk_root = sdk_dir.parent().unwrap_or(&sdk_dir);

    let mut ws_dep_paths: HashMap<String, PathBuf> = HashMap::new();
    for ws_dir in [Some(sdk_root), sdk_root.parent()].into_iter().flatten() {
        let ws_toml = ws_dir.join(CARGO_TOML);
        let Ok(text) = std::fs::read_to_string(&ws_toml) else {
            continue;
        };
        let Ok(table): Result<toml::Table, _> = text.parse() else {
            continue;
        };
        let Some(deps) = table
            .get("workspace")
            .and_then(toml::Value::as_table)
            .and_then(|w| w.get("dependencies"))
            .and_then(toml::Value::as_table)
        else {
            continue;
        };
        for (name, spec) in deps {
            if let Some(rel) = spec
                .as_table()
                .and_then(|t| t.get("path"))
                .and_then(toml::Value::as_str)
                && let Ok(canon) = dunce::canonicalize(ws_dir.join(rel))
                && canon.starts_with(sdk_root)
            {
                ws_dep_paths.entry(name.clone()).or_insert(canon);
            }
        }
    }

    let mut visited = BTreeSet::new();
    let mut queue = vec![sdk_dir.clone()];
    while let Some(dir) = queue.pop() {
        if !visited.insert(dir.clone()) {
            continue;
        }
        let manifest_path = dir.join(CARGO_TOML);
        let text = std::fs::read_to_string(&manifest_path).ok()?;
        let table: toml::Table = text.parse().ok()?;
        for section in ["dependencies", "build-dependencies"] {
            let Some(deps) = table.get(section).and_then(toml::Value::as_table) else {
                continue;
            };
            for (dep_name, spec) in deps {
                let Some(dep_table) = spec.as_table() else {
                    continue;
                };
                if let Some(rel) = dep_table.get("path").and_then(toml::Value::as_str) {
                    if let Ok(canon) = dunce::canonicalize(dir.join(rel))
                        && canon.starts_with(sdk_root)
                        && !visited.contains(&canon)
                    {
                        queue.push(canon);
                    }
                } else if dep_table
                    .get("workspace")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false)
                {
                    let key = dep_table
                        .get("package")
                        .and_then(toml::Value::as_str)
                        .unwrap_or(dep_name.as_str());
                    if let Some(canon) = ws_dep_paths.get(key)
                        && !visited.contains(canon)
                    {
                        queue.push(canon.clone());
                    }
                }
            }
        }
    }
    Some(visited)
}

/// Compute a SHA-256 fingerprint of all Cargo/Rust build configuration inputs
/// (`CARGO_*`/`RUST*`/`BAML_RUST_SDK_DIR` env overrides, resolved SDK crate
/// sources, workspace `Cargo.toml`, toolchain files, ancestor `.cargo/config*`,
/// and `$CARGO_HOME/config*`) shared by both Tier 1 provenance keys and Tier 2
/// symbol-hash baselines.
fn compute_cargo_config_fingerprint(home_dir: &Path, top: &Path) -> Option<String> {
    let mut hasher = Sha256::new();
    hasher.update(b"baml-cargo-config-v3\0");

    // Hash ALL Cargo/Rust/linker build-controlling environment variables
    // (`CARGO_*`, `RUSTFLAGS`, `RUSTC*`, `RUSTDOC*`, `RUSTUP_TOOLCHAIN`,
    // `BAML_RUST_SDK_DIR`, `BAML_CC`, `CC`, `BAML_LLD`, `BAML_SYSROOT`,
    // `BAML_RUSTC`) so any out-of-repo compiler or final-linker override
    // invalidates both Tier 1 provenance and Tier 2 symbol-hash baselines.
    #[expect(
        clippy::disallowed_methods,
        reason = "Cargo and native_link read CARGO_*/RUST*/BAML_CC/CC overrides directly from the process environment"
    )]
    let mut env_overrides: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            let s = k.to_string_lossy();
            s != "CARGO_PID"
                && (s == "CARGO"
                    || s.starts_with("CARGO_")
                    || s == "RUSTFLAGS"
                    || s == "RUSTC"
                    || s.starts_with("RUSTC_")
                    || s == "RUSTDOC"
                    || s.starts_with("RUSTDOC_")
                    || s == "RUSTUP_TOOLCHAIN"
                    || s == "BAML_RUST_SDK_DIR"
                    || s == "BAML_CC"
                    || s == "CC"
                    || s == "BAML_LLD"
                    || s == "BAML_SYSROOT"
                    || s == "BAML_RUSTC")
        })
        .collect();
    env_overrides.sort_by(|(a, _), (b, _)| a.cmp(b));
    hasher.update(b"env\0");
    hasher.update((env_overrides.len() as u64).to_le_bytes());
    for (k, v) in env_overrides {
        let kb = k.as_encoded_bytes();
        let vb = v.as_encoded_bytes();
        hasher.update((kb.len() as u64).to_le_bytes());
        hasher.update(kb);
        hasher.update([0]);
        hasher.update((vb.len() as u64).to_le_bytes());
        hasher.update(vb);
        hasher.update([0]);
    }

    // Home Cargo / toolchain / ancestor `.cargo/config*` files (walking ALL
    // ancestors above `top` up to the filesystem root, plus `$CARGO_HOME` /
    // `$HOME/.cargo` configs, so out-of-repo Cargo config changes invalidate
    // both Tier 1 provenance and Tier 2 baselines).
    hash_optional_file(&mut hasher, "home:Cargo.toml", &home_dir.join(CARGO_TOML))?;
    hash_optional_file(
        &mut hasher,
        "home:rust-toolchain.toml",
        &home_dir.join("rust-toolchain.toml"),
    )?;
    hash_optional_file(
        &mut hasher,
        "home:rust-toolchain",
        &home_dir.join("rust-toolchain"),
    )?;
    let hash_optional_external_config =
        |hasher: &mut Sha256, label: &str, path: &Path| -> Option<()> {
            hasher.update(label.as_bytes());
            hasher.update([0]);
            match std::fs::metadata(path) {
                Ok(meta) if meta.is_file() => {
                    let bytes = std::fs::read(path).ok()?;
                    hasher.update(b"file\0");
                    hasher.update((bytes.len() as u64).to_le_bytes());
                    hasher.update(&bytes);
                }
                Ok(_) => return None,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    hasher.update(b"missing\0");
                }
                Err(_) => return None,
            }
            Some(())
        };
    for dir in home_dir.ancestors() {
        if dir.starts_with(top) {
            let rel = repo_rel_key(top, dir)?;
            hash_optional_file(
                &mut hasher,
                &format!("cfg:{rel}/.cargo/config.toml"),
                &dir.join(".cargo/config.toml"),
            )?;
            hash_optional_file(
                &mut hasher,
                &format!("cfg:{rel}/.cargo/config"),
                &dir.join(".cargo/config"),
            )?;
        } else {
            let label = dir.to_string_lossy();
            hash_optional_external_config(
                &mut hasher,
                &format!("extcfg:{label}/.cargo/config.toml"),
                &dir.join(".cargo/config.toml"),
            )?;
            hash_optional_external_config(
                &mut hasher,
                &format!("extcfg:{label}/.cargo/config"),
                &dir.join(".cargo/config"),
            )?;
        }
    }
    let cargo_home = resolve_cargo_home_dir()?;
    hash_optional_external_config(
        &mut hasher,
        "cargo_home:config.toml",
        &cargo_home.join("config.toml"),
    )?;
    hash_optional_external_config(&mut hasher, "cargo_home:config", &cargo_home.join("config"))?;

    // Hash the resolved BAML Rust SDK (`baml_native_rt` and its reachable
    // sibling crates) so in-place edits to a mutable SDK checkout
    // (`BAML_RUST_SDK_DIR` or repo checkout) invalidate both Tier 1 provenance
    // and Tier 2 symbol-hash baselines without requiring SDK crates to reside
    // inside the project's git repository.
    if let Ok(sdk_dir) = super::sdk::resolve_rust_sdk() {
        let sdk_dirs = resolve_sdk_crate_dirs(&sdk_dir)?;
        hasher.update(b"resolved_sdk\0");
        for dir in &sdk_dirs {
            hasher.update(dir.to_string_lossy().as_bytes());
            hasher.update([0]);
            hash_dir_tree(&mut hasher, dir, home_dir, false, false, true)?;
        }
    }

    Some(format!("{:x}", hasher.finalize()))
}

fn compute_tier1_fingerprint(
    pkg_root: &Path,
    home_dir: &Path,
    top: &Path,
    target_triple: &str,
    profile: baml_db::manifest::RustProfile,
    strict: bool,
    closure: &CargoClosure,
) -> Option<String> {
    let pkg_rel = repo_rel_key(top, pkg_root)?;
    let cargo_config_fp = compute_cargo_config_fingerprint(home_dir, top)?;
    let mut hasher = Sha256::new();
    hasher.update(b"baml-tier1-provenance-v4\0");
    hasher.update(target_triple.as_bytes());
    hasher.update([0]);
    hasher.update(profile.as_str().as_bytes());
    hasher.update([0, u8::from(strict), 0]);
    hasher.update(pkg_rel.as_bytes());
    hasher.update([0]);
    hasher.update(b"cargo_cfg\0");
    hasher.update(cargo_config_fp.as_bytes());
    hasher.update([0]);

    // Scoped `Cargo.lock` entries for this package's Cargo dependency closure.
    let lock_path = home_dir.join(CARGO_LOCK);
    let lock_meta = std::fs::symlink_metadata(&lock_path).ok()?;
    if lock_meta.file_type().is_symlink() || !lock_meta.is_file() {
        return None;
    }
    let lock_text = std::fs::read_to_string(&lock_path).ok()?;
    let lock_entries = parse_lock_entries(&lock_text, &closure.lockfile_packages).ok()?;
    hasher.update(b"lock\0");
    for (fields, deps) in &lock_entries {
        for f in fields {
            hasher.update(f.as_bytes());
            hasher.update([0]);
        }
        hasher.update((deps.len() as u64).to_le_bytes());
        for d in deps {
            hasher.update(d.as_bytes());
            hasher.update([0]);
        }
    }

    // Resolved workspace-unified Cargo features for every package in closure.
    hasher.update(b"features\0");
    for (pkg_name, feats) in &closure.resolved_features {
        hasher.update(pkg_name.as_bytes());
        hasher.update([0]);
        hasher.update((feats.len() as u64).to_le_bytes());
        for f in feats {
            hasher.update(f.as_bytes());
            hasher.update([0]);
        }
    }

    // All local crate directories in this package's Cargo closure.
    hasher.update(b"local_dirs\0");
    for local_dir in &closure.local_dirs {
        let canon = dunce::canonicalize(local_dir).ok()?;
        if !canon.starts_with(top) {
            return None;
        }
        let rel = repo_rel_key(top, &canon)?;
        hasher.update(rel.as_bytes());
        hasher.update([0]);
        let is_pkg = canon == pkg_root;
        hash_dir_tree(&mut hasher, &canon, home_dir, is_pkg, true, true)?;
    }

    // All resolved SDK crate directories in this package's Cargo closure
    // (`baml_native_rt` and its reachable siblings), hashed unconditionally so
    // mutable checkouts (`BAML_RUST_SDK_DIR` or repo checkouts) are always
    // content-verified.
    hasher.update(b"sdk_dirs\0");
    for sdk_dir in &closure.sdk_dirs {
        let canon = dunce::canonicalize(sdk_dir).ok()?;
        hasher.update(canon.to_string_lossy().as_bytes());
        hasher.update([0]);
        hash_dir_tree(&mut hasher, &canon, home_dir, false, false, true)?;
    }

    Some(sha256_hex(hasher))
}

fn tier1_record_path(home_dir: &Path, fingerprint: &str) -> PathBuf {
    RustDirs::of(home_dir)
        .target()
        .join(TIER1_INPUTS_DIR)
        .join(format!("{fingerprint}.json"))
}

/// Extract a verified [`Tier1InputRecord`] from the exact `.d` dep-info and
/// `build.rs` stdout files produced by a Cargo build for `closure`.
///
/// Returns `None` (refusing to record provenance) whenever coverage is
/// incomplete, any crate or build script depends on an ambient env var, any
/// watched path escapes `top` or traverses a symlink, or any file is unreadable.
#[allow(clippy::too_many_arguments)]
fn build_tier1_input_record(
    home_dir: &Path,
    top: &Path,
    closure: &CargoClosure,
    dep_info_files: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_script_dep_info_files: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_script_outputs: &BTreeMap<String, BTreeSet<PathBuf>>,
) -> Option<Tier1InputRecord> {
    let baml_dir = home_dir.join(".baml");
    let mut watched_set: BTreeSet<PathBuf> = BTreeSet::new();
    let mut default_tracked_set: BTreeSet<PathBuf> = BTreeSet::new();
    let mut crate_rustc_envs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // 1. Inspect every declared custom-build (`build.rs`) target in `closure`.
    for (pkg_name, crate_names, manifest_dir) in &closure.local_build_scripts {
        let underscored = pkg_name.replace('-', "_");
        let output_files = build_script_outputs.get(&underscored)?;
        if output_files.is_empty() {
            return None;
        }
        let bs_deps = build_script_dep_info_files.get(&underscored)?;
        if bs_deps.is_empty() {
            return None;
        }
        // Check `build.rs`'s own `.d` dep-info files (never inheriting library
        // `rustc-env` / `OUT_DIR` exemptions).
        for dep_path in bs_deps {
            let text = std::fs::read_to_string(dep_path).ok()?;
            for line in text.lines() {
                if let Some(rest) = line.trim_start().strip_prefix("# env-dep:") {
                    let key = rest.split_once('=').map_or(rest, |(k, _)| k);
                    if !is_cargo_synthesized_env_dep(key) {
                        return None;
                    }
                }
            }
            for dep in parse_dep_info_paths(&text) {
                let abs = if dep.is_absolute() {
                    dep
                } else {
                    home_dir.join(dep)
                };
                let resolved = canonicalize_or_resolve_missing(&abs, top)?;
                if !resolved.starts_with(&baml_dir) {
                    if !resolved.starts_with(top) {
                        return None;
                    }
                    watched_set.insert(resolved);
                }
            }
        }

        let mut common_envs: Option<BTreeSet<String>> = None;
        for output_file in output_files {
            let text = std::fs::read_to_string(output_file).ok()?;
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
                    return None;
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
                    let resolved = canonicalize_or_resolve_missing(&abs, top)?;
                    if !resolved.starts_with(&baml_dir) {
                        if !resolved.starts_with(top) {
                            return None;
                        }
                        watched_set.insert(resolved);
                    }
                }
            }
            if !saw_rerun_if_changed {
                let resolved_dir = canonicalize_or_resolve_missing(manifest_dir, top)?;
                if !resolved_dir.starts_with(top) {
                    return None;
                }
                default_tracked_set.insert(resolved_dir);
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
                    .and_modify(|existing| {
                        *existing = existing.intersection(&envs).cloned().collect();
                    })
                    .or_insert_with(|| envs.clone());
            }
        }
    }

    // 2. Inspect every local library / proc-macro crate's `.d` dep-info files.
    for krate in &closure.local_crate_names {
        let dep_paths = dep_info_files.get(krate)?;
        if dep_paths.is_empty() {
            return None;
        }
        for dep_path in dep_paths {
            let text = std::fs::read_to_string(dep_path).ok()?;
            for line in text.lines() {
                if let Some(rest) = line.trim_start().strip_prefix("# env-dep:") {
                    let key = rest.split_once('=').map_or(rest, |(k, _)| k);
                    let allowed_by_build_script = crate_rustc_envs
                        .get(krate)
                        .is_some_and(|vars| vars.contains(key));
                    if !is_cargo_synthesized_env_dep(key) && !allowed_by_build_script {
                        return None;
                    }
                }
            }
            for dep in parse_dep_info_paths(&text) {
                let abs = if dep.is_absolute() {
                    dep
                } else {
                    home_dir.join(dep)
                };
                let resolved = canonicalize_or_resolve_missing(&abs, top)?;
                if !resolved.starts_with(&baml_dir) {
                    if !resolved.starts_with(top) {
                        return None;
                    }
                    watched_set.insert(resolved);
                }
            }
        }
    }

    // 2b. Verify SDK crates did not read ambient env vars, run custom build
    //     scripts, or depend on files outside their hashed `sdk_dirs` (e.g.
    //     `include_str!("../../shared.txt")` added in a mutable SDK checkout).
    if !closure.sdk_build_scripts.is_empty() {
        return None;
    }
    for krate in &closure.sdk_crate_names {
        let dep_paths = dep_info_files.get(krate)?;
        if dep_paths.is_empty() {
            return None;
        }
        for dep_path in dep_paths {
            let text = std::fs::read_to_string(dep_path).ok()?;
            for line in text.lines() {
                if let Some(rest) = line.trim_start().strip_prefix("# env-dep:") {
                    let key = rest.split_once('=').map_or(rest, |(k, _)| k);
                    if !is_cargo_synthesized_env_dep(key) {
                        return None;
                    }
                }
            }
            for dep in parse_dep_info_paths(&text) {
                let abs = if dep.is_absolute() {
                    dep
                } else {
                    home_dir.join(dep)
                };
                let in_baml = canonicalize_or_resolve_missing(&abs, &baml_dir)
                    .is_some_and(|r| r.starts_with(&baml_dir));
                if !in_baml && !sdk_dep_is_hashed_and_stamped(&abs, &closure.sdk_dirs) {
                    return None;
                }
            }
        }
    }

    // 3. Snapshot build-time content digests for all watched paths and
    //    default-tracked manifest directories so later commits without a
    //    rebuild are detected even if the watched file changed before `HEAD`.
    let mut watched_paths = BTreeMap::new();
    for path in watched_set {
        let digest = hash_watched_path(&path, home_dir, false)?;
        watched_paths.insert(path, digest);
    }
    let mut default_tracked_dirs = BTreeMap::new();
    for dir in default_tracked_set {
        let digest = hash_watched_path(&dir, home_dir, true)?;
        default_tracked_dirs.insert(dir, digest);
    }

    Some(Tier1InputRecord {
        watched_paths,
        default_tracked_dirs,
    })
}

/// Returns `true` iff `abs` resolves (without symlinks inside the SDK root) to
/// a regular file inside one of `sdk_dirs` that is actually covered by SDK
/// content hashing and write-stamp verification (specifically excluding each
/// SDK crate's `target/` directory, which both `hash_dir_tree` and
/// `collect_input_stamps` skip).
fn sdk_dep_is_hashed_and_stamped(abs: &Path, sdk_dirs: &BTreeSet<PathBuf>) -> bool {
    sdk_dirs.iter().any(|dir| {
        let Some(resolved) = canonicalize_or_resolve_missing(abs, dir) else {
            return false;
        };
        resolved.starts_with(dir)
            && !resolved.starts_with(dir.join("target"))
            && std::fs::symlink_metadata(&resolved)
                .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
    })
}

/// Write-sensitive filesystem stamp for detecting edit-and-revert races during
/// a Cargo invocation even when file bytes return to `HEAD` before post-build
/// verification runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileWriteStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

fn meta_write_stamp(meta: &std::fs::Metadata) -> Option<FileWriteStamp> {
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(FileWriteStamp {
            len: meta.len(),
            modified,
            ino: meta.ino(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        })
    }
    #[cfg(not(unix))]
    {
        Some(FileWriteStamp {
            len: meta.len(),
            modified,
        })
    }
}

fn file_write_stamp(path: &Path) -> Option<FileWriteStamp> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    meta_write_stamp(&meta)
}

fn collect_input_stamps(
    pkg_root: &Path,
    home_dir: &Path,
    top: &Path,
    closure: &CargoClosure,
) -> Option<BTreeMap<PathBuf, Option<FileWriteStamp>>> {
    let mut stamps = BTreeMap::new();
    let baml_dir = home_dir.join(".baml");
    let home_lock = home_dir.join(CARGO_LOCK);
    let stamp_in_repo_optional =
        |stamps: &mut BTreeMap<PathBuf, Option<FileWriteStamp>>, path: PathBuf| -> Option<()> {
            match std::fs::symlink_metadata(&path) {
                Ok(_) => {
                    stamps.insert(path.clone(), Some(file_write_stamp(&path)?));
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    stamps.insert(path, None);
                }
                Err(_) => return None,
            }
            Some(())
        };
    let stamp_external_optional =
        |stamps: &mut BTreeMap<PathBuf, Option<FileWriteStamp>>, path: PathBuf| -> Option<()> {
            match std::fs::metadata(&path) {
                Ok(meta) => {
                    stamps.insert(path, Some(meta_write_stamp(&meta)?));
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    stamps.insert(path, None);
                }
                Err(_) => return None,
            }
            Some(())
        };
    for path in [
        home_dir.join(CARGO_TOML),
        home_lock.clone(),
        home_dir.join("rust-toolchain.toml"),
        home_dir.join("rust-toolchain"),
    ] {
        stamp_in_repo_optional(&mut stamps, path)?;
    }
    for dir in home_dir.ancestors() {
        for rel in [".cargo/config.toml", ".cargo/config"] {
            let path = dir.join(rel);
            if dir.starts_with(top) {
                stamp_in_repo_optional(&mut stamps, path)?;
            } else {
                stamp_external_optional(&mut stamps, path)?;
            }
        }
    }
    let cargo_home = resolve_cargo_home_dir()?;
    stamp_external_optional(&mut stamps, cargo_home.join("config.toml"))?;
    stamp_external_optional(&mut stamps, cargo_home.join("config"))?;
    for local_dir in &closure.local_dirs {
        let canon = dunce::canonicalize(local_dir).ok()?;
        let is_pkg = canon == pkg_root;
        let target_dir = canon.join("target");
        let mut stack = vec![canon];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir).ok()?;
            for entry in entries {
                let entry = entry.ok()?;
                let path = entry.path();
                if path == baml_dir || path == target_dir || path == home_lock {
                    continue;
                }
                let ft = entry.file_type().ok()?;
                if ft.is_symlink() {
                    if !is_pkg || is_rust_managed_file(pkg_root, &path) || path.is_dir() {
                        return None;
                    }
                    continue;
                }
                if ft.is_dir() {
                    stack.push(path);
                } else if ft.is_file() {
                    if is_pkg && !is_rust_managed_file(pkg_root, &path) {
                        continue;
                    }
                    stamps.insert(path.clone(), Some(file_write_stamp(&path)?));
                }
            }
        }
    }
    for sdk_dir in &closure.sdk_dirs {
        let canon = dunce::canonicalize(sdk_dir).ok()?;
        let target_dir = canon.join("target");
        let mut stack = vec![canon];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir).ok()?;
            for entry in entries {
                let entry = entry.ok()?;
                let path = entry.path();
                if path == baml_dir || path == target_dir {
                    continue;
                }
                let ft = entry.file_type().ok()?;
                if ft.is_symlink() {
                    return None;
                }
                if ft.is_dir() {
                    stack.push(path);
                } else if ft.is_file() {
                    stamps.insert(path.clone(), Some(file_write_stamp(&path)?));
                }
            }
        }
    }
    Some(stamps)
}

/// Verify that a file or directory's `mtime` (and Unix `ctime`) is not strictly
/// newer than `cutoff`.
pub(super) fn meta_unmodified_since(meta: &std::fs::Metadata, cutoff: SystemTime) -> bool {
    let Ok(modified) = meta.modified() else {
        return false;
    };
    if modified > cutoff {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if let Ok(cutoff_epoch) = cutoff.duration_since(std::time::UNIX_EPOCH) {
            let c_sec = meta.ctime();
            let c_nsec = meta.ctime_nsec();
            if c_sec >= 0 && c_nsec >= 0 {
                let c_dur = std::time::Duration::new(
                    c_sec.cast_unsigned(),
                    u32::try_from(c_nsec).unwrap_or(u32::MAX),
                );
                if c_dur > cutoff_epoch {
                    return false;
                }
            }
        }
    }
    true
}

/// Verify that `path` (file or directory) exists and has no directory or file
/// modified strictly after `cutoff`, rejecting missing/transient watched paths
/// and inputs edited, created, or reverted during Cargo.
fn watched_path_unmodified_since(
    path: &Path,
    home_dir: &Path,
    cutoff: SystemTime,
    skip_target: bool,
) -> bool {
    let baml_dir = home_dir.join(".baml");
    let root_target = path.join("target");
    let mut stack = vec![path.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&cur) else {
            return false;
        };
        if meta.file_type().is_symlink() {
            return false;
        }
        if meta.is_dir() {
            if !meta_unmodified_since(&meta, cutoff) {
                return false;
            }
            let Ok(entries) = std::fs::read_dir(&cur) else {
                return false;
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    return false;
                };
                let p = entry.path();
                if p == baml_dir || (skip_target && p == root_target) {
                    continue;
                }
                stack.push(p);
            }
        } else if meta.is_file() {
            if !meta_unmodified_since(&meta, cutoff) {
                return false;
            }
        } else {
            return false;
        }
    }
    true
}

/// Verified snapshot of a package's Rust inputs at the moment Tier 2 discovery
/// captured its staticlib archive. Re-checking [`Self::still_matches`] before
/// handing a narrowed selection to the native runner ensures concurrent edits
/// made after discovery cannot leave a pruned test unrun.
#[derive(Clone)]
pub(crate) struct DiscoveryInputGuard {
    pkg_root: PathBuf,
    home_dir: PathBuf,
    top: PathBuf,
    triple: String,
    profile: baml_db::manifest::RustProfile,
    rust_options: RustOptions,
    cargo_config_fingerprint: String,
    fingerprint: String,
    input_stamps: BTreeMap<PathBuf, Option<FileWriteStamp>>,
    record: Tier1InputRecord,
    /// Optional separately-linked native library check captured during Tier 2
    /// discovery: `(link_inputs, linked_libs, expected_link_fingerprint)`.
    link_check: Option<(crate::native_link::ExtraLinkInputs, Vec<String>, String)>,
}

impl DiscoveryInputGuard {
    /// Returns `true` iff every Rust source, lockfile entry, Cargo config,
    /// watched `.d`/`build.rs` path, and default-tracked manifest directory
    /// still matches the state verified during Tier 2 discovery.
    pub(crate) fn still_matches(&self) -> bool {
        // Re-resolve the effective Rust profile from the current manifest so an
        // edit to `[rust].profile` between discovery and build invalidates the
        // guard rather than hashing against the stale stored profile.
        let Ok(current_profile) = resolve_profile(
            &Home::new(self.home_dir.clone()),
            self.rust_options.rust_profile,
        ) else {
            return false;
        };
        if current_profile != self.profile {
            return false;
        }
        if compute_cargo_config_fingerprint(&self.home_dir, &self.top).as_deref()
            != Some(self.cargo_config_fingerprint.as_str())
        {
            return false;
        }
        let manifest_path = self.pkg_root.join(CARGO_TOML);
        let Some(closure) = read_cargo_closure(
            &manifest_path,
            &self.home_dir,
            &self.triple,
            self.rust_options,
        ) else {
            return false;
        };
        let Some(post_fp) = compute_tier1_fingerprint(
            &self.pkg_root,
            &self.home_dir,
            &self.top,
            &self.triple,
            self.profile,
            self.rust_options.strict,
            &closure,
        ) else {
            return false;
        };
        if post_fp != self.fingerprint {
            return false;
        }
        let Some(post_stamps) =
            collect_input_stamps(&self.pkg_root, &self.home_dir, &self.top, &closure)
        else {
            return false;
        };
        if post_stamps != self.input_stamps {
            return false;
        }
        for (watched, build_digest) in &self.record.watched_paths {
            let Some(resolved) = canonicalize_or_resolve_missing(watched, &self.top) else {
                return false;
            };
            if !resolved.starts_with(&self.top)
                || hash_watched_path(&resolved, &self.home_dir, false).as_deref()
                    != Some(build_digest.as_str())
            {
                return false;
            }
        }
        for (manifest_dir, build_digest) in &self.record.default_tracked_dirs {
            let Some(resolved) = canonicalize_or_resolve_missing(manifest_dir, &self.top) else {
                return false;
            };
            if !resolved.starts_with(&self.top)
                || hash_watched_path(&resolved, &self.home_dir, true).as_deref()
                    != Some(build_digest.as_str())
            {
                return false;
            }
        }
        if let Some((link, linked_libs, expected_link_fp)) = &self.link_check
            && symbol_hash::compute_link_fingerprint(link, linked_libs, None)
                .ok()
                .as_deref()
                != Some(expected_link_fp.as_str())
        {
            return false;
        }
        true
    }
}

/// Pre-build snapshot captured BEFORE Cargo runs so post-build provenance and
/// `HEAD` symbol-hash recording can reject any source or watched-file edit
/// (including edit-and-revert races) made before or during the Cargo invocation.
pub(super) struct PreBuildTier1Snapshot {
    top: PathBuf,
    head_commit: String,
    target_triple: String,
    profile: baml_db::manifest::RustProfile,
    strict: bool,
    cargo_config_fingerprint: String,
    started_at: SystemTime,
    dirty_files: BTreeSet<PathBuf>,
    fingerprints: BTreeMap<PathBuf, String>,
    input_stamps: BTreeMap<PathBuf, BTreeMap<PathBuf, Option<FileWriteStamp>>>,
    generated_stamps: BTreeMap<PathBuf, Option<FileWriteStamp>>,
}

/// Stamp every generated BAML Rust crate (`baml_<pkg>`, `connectors_<pkg>`) and
/// the program manifest/source (`Cargo.toml`, `src/`) so any concurrent `baml`
/// process rewriting `.baml/rust/generated/` or `program_dir` during Cargo
/// (even if reverted before Cargo exits) prevents archive certification and
/// Tier 2 narrowing.
fn collect_generated_stamps(
    packages: &[RustPackage],
    program_dir: &Path,
) -> Option<BTreeMap<PathBuf, Option<FileWriteStamp>>> {
    let mut stamps = BTreeMap::new();
    let stamp_tree =
        |stamps: &mut BTreeMap<PathBuf, Option<FileWriteStamp>>, root: PathBuf| -> Option<()> {
            let mut stack = vec![root];
            while let Some(dir) = stack.pop() {
                let entries = std::fs::read_dir(&dir).ok()?;
                for entry in entries {
                    let entry = entry.ok()?;
                    let path = entry.path();
                    let ft = entry.file_type().ok()?;
                    if ft.is_symlink() {
                        return None;
                    }
                    if ft.is_dir() {
                        stack.push(path);
                    } else if ft.is_file() {
                        stamps.insert(path.clone(), Some(file_write_stamp(&path)?));
                    }
                }
            }
            Some(())
        };
    for pkg in packages {
        stamp_tree(&mut stamps, pkg.types())?;
        stamp_tree(&mut stamps, pkg.connectors())?;
    }
    let prog_manifest = program_dir.join(CARGO_TOML);
    stamps.insert(
        prog_manifest.clone(),
        Some(file_write_stamp(&prog_manifest)?),
    );
    stamp_tree(&mut stamps, program_dir.join("src"))?;
    Some(stamps)
}

impl PreBuildTier1Snapshot {
    pub(super) fn started_at(&self) -> SystemTime {
        self.started_at
    }
}

fn collect_git_dirty_files(
    top: &Path,
    home_dir: &Path,
    head_commit: &str,
) -> Option<BTreeSet<PathBuf>> {
    if has_hidden_index_flags(top, ".").unwrap_or(true) {
        return None;
    }
    let diff = git_output(
        top,
        &[
            "--literal-pathspecs",
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            head_commit,
        ],
    )
    .ok()?;
    let untracked = git_output(top, &["--literal-pathspecs", "ls-files", "--others", "-z"]).ok()?;
    let baml_dir = home_dir.join(".baml");
    let mut out = BTreeSet::new();
    for raw in diff
        .split(|&b| b == 0)
        .chain(untracked.split(|&b| b == 0))
        .filter(|p| !p.is_empty())
    {
        let rel = std::str::from_utf8(raw).ok()?;
        let abs = top.join(rel);
        if abs.starts_with(&baml_dir) {
            continue;
        }
        out.insert(abs);
    }
    Some(out)
}

fn path_overlaps_dirty(path: &Path, dirty_files: &BTreeSet<PathBuf>) -> bool {
    dirty_files
        .iter()
        .any(|d| d == path || d.starts_with(path) || path.starts_with(d))
}

/// Snapshot pre-build content-addressed Tier 1 fingerprints and git working-tree
/// cleanliness BEFORE Cargo runs, so post-build provenance and `HEAD`
/// symbol-hash recording can refuse to bind Cargo outputs to a source or
/// watched-file state that changed before or during compilation.
pub(super) fn snapshot_pre_build_state(
    home_dir: &Path,
    packages: &[RustPackage],
    program_dir: &Path,
    triple: &str,
    profile: baml_db::manifest::RustProfile,
    rust_options: RustOptions,
) -> Option<PreBuildTier1Snapshot> {
    let home_dir = real_path(home_dir);
    let (top, head_commit) = resolve_git_head(&home_dir)?;
    let cargo_config_fingerprint = compute_cargo_config_fingerprint(&home_dir, &top)?;
    let dirty_files = collect_git_dirty_files(&top, &home_dir, &head_commit)?;
    let generated_stamps = collect_generated_stamps(packages, program_dir)?;
    let started_at = SystemTime::now();
    let mut fingerprints = BTreeMap::new();
    let mut input_stamps = BTreeMap::new();
    for pkg in packages {
        let pkg_root = real_path(&pkg.dir);
        let manifest_path = pkg_root.join(CARGO_TOML);
        if !manifest_path.is_file() {
            continue;
        }
        let Some(closure) = read_cargo_closure(&manifest_path, &home_dir, triple, rust_options)
        else {
            continue;
        };
        let Some(stamps) = collect_input_stamps(&pkg_root, &home_dir, &top, &closure) else {
            continue;
        };
        if let Some(fp) = compute_tier1_fingerprint(
            &pkg_root,
            &home_dir,
            &top,
            triple,
            profile,
            rust_options.strict,
            &closure,
        ) {
            fingerprints.insert(pkg_root.clone(), fp);
            input_stamps.insert(pkg_root, stamps);
        }
    }
    Some(PreBuildTier1Snapshot {
        top,
        head_commit,
        target_triple: triple.to_owned(),
        profile,
        strict: rust_options.strict,
        cargo_config_fingerprint,
        started_at,
        dirty_files,
        fingerprints,
        input_stamps,
        generated_stamps,
    })
}

/// Read-only pre/post build verification for Tier 2 discovery Cargo builds.
///
/// Unlike [`record_verified_tier1_inputs`], discovery operates on a working tree
/// that may have uncommitted Rust edits relative to `HEAD`, so it does not
/// require git cleanliness — instead it proves that no Rust input, Cargo config,
/// lockfile entry, or watched `.d`/`build.rs` file changed during the discovery
/// Cargo invocation and returns a [`DiscoveryInputGuard`] per verified package.
#[allow(clippy::too_many_arguments)]
pub(super) fn verify_discovery_build_inputs(
    home_dir: &Path,
    packages: &[RustPackage],
    all_packages: &[RustPackage],
    program_dir: &Path,
    triple: &str,
    profile: baml_db::manifest::RustProfile,
    rust_options: RustOptions,
    pre: &PreBuildTier1Snapshot,
    link_check: Option<&(crate::native_link::ExtraLinkInputs, Vec<String>, String)>,
    dep_info_files: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_script_dep_info_files: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_script_outputs: &BTreeMap<String, BTreeSet<PathBuf>>,
) -> BTreeMap<PathBuf, DiscoveryInputGuard> {
    let mut verified = BTreeMap::new();
    if pre.fingerprints.is_empty()
        || triple != pre.target_triple
        || profile != pre.profile
        || rust_options.strict != pre.strict
    {
        return verified;
    }
    if collect_generated_stamps(all_packages, program_dir).as_ref() != Some(&pre.generated_stamps) {
        return verified;
    }
    let home_dir = real_path(home_dir);
    let Some((top, _)) = resolve_git_head(&home_dir) else {
        return verified;
    };
    if top != pre.top {
        return verified;
    }
    let Some(post_cargo_config_fp) = compute_cargo_config_fingerprint(&home_dir, &top) else {
        return verified;
    };
    if post_cargo_config_fp != pre.cargo_config_fingerprint {
        return verified;
    }
    for pkg in packages {
        let pkg_root = real_path(&pkg.dir);
        let Some(pre_fp) = pre.fingerprints.get(&pkg_root) else {
            continue;
        };
        let Some(pre_stamps) = pre.input_stamps.get(&pkg_root) else {
            continue;
        };
        let manifest_path = pkg_root.join(CARGO_TOML);
        if !manifest_path.is_file() {
            continue;
        }
        let Some(closure) = read_cargo_closure(&manifest_path, &home_dir, triple, rust_options)
        else {
            continue;
        };
        let Some(record) = build_tier1_input_record(
            &home_dir,
            &top,
            &closure,
            dep_info_files,
            build_script_dep_info_files,
            build_script_outputs,
        ) else {
            continue;
        };
        let Some(post_fp) = compute_tier1_fingerprint(
            &pkg_root,
            &home_dir,
            &top,
            triple,
            profile,
            rust_options.strict,
            &closure,
        ) else {
            continue;
        };
        if post_fp != *pre_fp {
            continue;
        }
        let Some(post_stamps) = collect_input_stamps(&pkg_root, &home_dir, &top, &closure) else {
            continue;
        };
        if post_stamps != *pre_stamps {
            continue;
        }
        let watched_stable = record
            .watched_paths
            .keys()
            .all(|p| watched_path_unmodified_since(p, &home_dir, pre.started_at, false))
            && record
                .default_tracked_dirs
                .keys()
                .all(|p| watched_path_unmodified_since(p, &home_dir, pre.started_at, true));
        if !watched_stable {
            continue;
        }
        verified.insert(
            pkg_root.clone(),
            DiscoveryInputGuard {
                pkg_root,
                home_dir: home_dir.clone(),
                top: top.clone(),
                triple: triple.to_owned(),
                profile,
                rust_options,
                cargo_config_fingerprint: post_cargo_config_fp.clone(),
                fingerprint: post_fp,
                input_stamps: post_stamps,
                record,
                link_check: link_check.cloned(),
            },
        );
    }
    verified
}

/// Best-effort persistence of content-addressed Tier 1 provenance records
/// immediately after a workspace-unified native executable build succeeds.
///
/// Only certifies a package when:
/// 1. `HEAD` did not move during Cargo (`pre.head_commit == post_head`),
/// 2. the package's content-addressed fingerprint matches pre-build, and
/// 3. every Rust input, watched `.d` / `build.rs` path, and default-tracked
///    manifest directory matched `HEAD` BOTH before Cargo started and after
///    Cargo finished (rejecting both mid-build edits and edit-then-revert races).
///
/// Returns [`VerifiedHeadBuild`] carrying the exact commit, target triple,
/// profile, strictness, Cargo configuration fingerprint, and verified package
/// roots for gating `HEAD` Tier 2 symbol-hash snapshot writes.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_verified_tier1_inputs(
    home_dir: &Path,
    packages: &[RustPackage],
    program_dir: &Path,
    triple: &str,
    profile: baml_db::manifest::RustProfile,
    rust_options: RustOptions,
    pre: &PreBuildTier1Snapshot,
    dep_info_files: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_script_dep_info_files: &BTreeMap<String, BTreeSet<PathBuf>>,
    build_script_outputs: &BTreeMap<String, BTreeSet<PathBuf>>,
) -> Option<VerifiedHeadBuild> {
    if pre.fingerprints.is_empty()
        || triple != pre.target_triple
        || profile != pre.profile
        || rust_options.strict != pre.strict
    {
        return None;
    }
    if collect_generated_stamps(packages, program_dir).as_ref() != Some(&pre.generated_stamps) {
        return None;
    }
    let home_dir = real_path(home_dir);
    let (top, post_head) = resolve_git_head(&home_dir)?;
    if top != pre.top || post_head != pre.head_commit {
        return None;
    }
    let post_cargo_config_fp = compute_cargo_config_fingerprint(&home_dir, &top)?;
    if post_cargo_config_fp != pre.cargo_config_fingerprint {
        return None;
    }
    if home_cargo_config_changed(&home_dir, &top, &post_head).unwrap_or(true) {
        return None;
    }
    let dir = RustDirs::of(&home_dir).target().join(TIER1_INPUTS_DIR);
    let home_lock = home_dir.join(CARGO_LOCK);
    let mut verified_packages = BTreeSet::new();

    for pkg in packages {
        let pkg_root = real_path(&pkg.dir);
        let Some(pre_fp) = pre.fingerprints.get(&pkg_root) else {
            continue;
        };
        let manifest_path = pkg_root.join(CARGO_TOML);
        if !manifest_path.is_file() {
            continue;
        }
        let Some(closure) = read_cargo_closure(&manifest_path, &home_dir, triple, rust_options)
        else {
            continue;
        };
        let Some(record) = build_tier1_input_record(
            &home_dir,
            &top,
            &closure,
            dep_info_files,
            build_script_dep_info_files,
            build_script_outputs,
        ) else {
            continue;
        };
        let Some(post_fp) = compute_tier1_fingerprint(
            &pkg_root,
            &home_dir,
            &top,
            triple,
            profile,
            rust_options.strict,
            &closure,
        ) else {
            continue;
        };
        if post_fp != *pre_fp {
            continue;
        }
        // Reject edit-and-revert races during Cargo by confirming write-sensitive
        // filesystem metadata (`len`, `mtime`, Unix `ino`/`ctime`) is unchanged.
        let Some(pre_stamps) = pre.input_stamps.get(&pkg_root) else {
            continue;
        };
        let Some(post_stamps) = collect_input_stamps(&pkg_root, &home_dir, &top, &closure) else {
            continue;
        };
        if post_stamps != *pre_stamps {
            continue;
        }
        let Some(post_dirty) = collect_git_dirty_files(&top, &home_dir, &post_head) else {
            continue;
        };
        if !closure.lockfile_packages.is_empty()
            && scoped_cargo_lock_changed(&home_dir, &top, &post_head, &closure.lockfile_packages)
                .unwrap_or(true)
        {
            continue;
        }
        // Every watched path and default-tracked directory must have matched
        // `HEAD` both before Cargo started and after recording finished, and
        // must not have been written during the Cargo invocation.
        let watched_clean = record.watched_paths.keys().all(|p| {
            !path_overlaps_dirty(p, &pre.dirty_files)
                && !path_overlaps_dirty(p, &post_dirty)
                && watched_path_unmodified_since(p, &home_dir, pre.started_at, false)
        }) && record.default_tracked_dirs.keys().all(|p| {
            !path_overlaps_dirty(p, &pre.dirty_files)
                && !path_overlaps_dirty(p, &post_dirty)
                && watched_path_unmodified_since(p, &home_dir, pre.started_at, true)
        });
        if !watched_clean {
            continue;
        }
        // Every local crate dir must also have been clean relative to `HEAD`
        // both before and after Cargo (excluding each crate's ordinary `target/`
        // directory, non-Rust files in `pkg_root` unless watched above, and
        // `home/Cargo.lock` which was checked scoped above).
        let local_clean = closure.local_dirs.iter().all(|local_dir| {
            let Ok(canon) = dunce::canonicalize(local_dir) else {
                return false;
            };
            let is_pkg = canon == pkg_root;
            let crate_target = canon.join("target");
            let check_set = |set: &BTreeSet<PathBuf>| {
                !set.iter().any(|d| {
                    if !d.starts_with(&canon) || *d == home_lock || d.starts_with(&crate_target) {
                        return false;
                    }
                    !is_pkg || is_rust_managed_file(&pkg_root, d)
                })
            };
            check_set(&pre.dirty_files) && check_set(&post_dirty)
        });
        if !local_clean {
            continue;
        }
        if let Ok(json) = serde_json::to_string_pretty(&record) {
            let _ = std::fs::create_dir_all(&dir);
            if baml_rust_workspace::write_file_if_changed_atomic(
                &tier1_record_path(&home_dir, &post_fp),
                &json,
            )
            .is_ok()
            {
                verified_packages.insert(pkg_root);
            }
        }
    }
    Some(VerifiedHeadBuild {
        commit: post_head,
        target_triple: pre.target_triple.clone(),
        profile,
        strict: rust_options.strict,
        cargo_config_fingerprint: post_cargo_config_fp,
        packages: verified_packages,
    })
}

/// Verify that a content-addressed [`Tier1InputRecord`] exists for
/// `fingerprint` and that every recorded watched input and default-tracked
/// directory still matches BOTH its build-time digest and `base_commit`.
fn verify_tier1_provenance_record(
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    fingerprint: &str,
) -> Result<Option<Tier1InputRecord>> {
    let path = tier1_record_path(home_dir, fingerprint);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let Ok(record): Result<Tier1InputRecord, _> = serde_json::from_str(&text) else {
        return Ok(None);
    };
    for (watched, build_digest) in &record.watched_paths {
        let Some(resolved) = canonicalize_or_resolve_missing(watched, top) else {
            return Ok(None);
        };
        if !resolved.starts_with(top) {
            return Ok(None);
        }
        if hash_watched_path(&resolved, home_dir, false).as_deref() != Some(build_digest.as_str()) {
            return Ok(None);
        }
        if path_changed_vs_commit(&resolved, top, base_commit)? {
            return Ok(None);
        }
    }
    for (manifest_dir, build_digest) in &record.default_tracked_dirs {
        let Some(resolved) = canonicalize_or_resolve_missing(manifest_dir, top) else {
            return Ok(None);
        };
        if !resolved.starts_with(top) {
            return Ok(None);
        }
        if hash_watched_path(&resolved, home_dir, true).as_deref() != Some(build_digest.as_str()) {
            return Ok(None);
        }
        if local_crate_dir_changed(&resolved, home_dir, top, base_commit, false, true)? {
            return Ok(None);
        }
    }
    Ok(Some(record))
}

#[cfg(test)]
fn verify_tier1_provenance(
    home_dir: &Path,
    top: &Path,
    base_commit: &str,
    fingerprint: &str,
) -> Result<bool> {
    Ok(verify_tier1_provenance_record(home_dir, top, base_commit, fingerprint)?.is_some())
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
    fn tier1_provenance_rejects_missing_stale_or_mismatched_builds() {
        let tmp = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(tmp.path()).unwrap();
        let pkg_dir = home.join("pkg");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        let lib_rs = pkg_dir.join("lib.rs");
        std::fs::write(&lib_rs, "pub fn x() -> i64 { 1 }\n").unwrap();
        std::fs::write(
            home.join("Cargo.toml"),
            "[workspace]\nmembers = [\"pkg\"]\n",
        )
        .unwrap();
        std::fs::write(
            home.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"my_pkg\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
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

        let mut closure = CargoClosure {
            local_dirs: BTreeSet::from([pkg_dir.clone()]),
            sdk_dirs: BTreeSet::new(),
            sdk_crate_names: BTreeSet::new(),
            sdk_build_scripts: Vec::new(),
            local_crate_names: BTreeSet::from(["my_pkg".to_string()]),
            local_build_scripts: Vec::new(),
            lockfile_packages: BTreeSet::from(["my_pkg".to_string()]),
            resolved_features: BTreeMap::from([(
                "my_pkg".to_string(),
                BTreeSet::from(["default".to_string()]),
            )]),
        };

        let fp = compute_tier1_fingerprint(
            &pkg_dir,
            &home,
            &home,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            false,
            &closure,
        )
        .unwrap();

        // 1. Missing provenance record => conservatively dirty (`false`).
        assert!(!verify_tier1_provenance(&home, &home, "HEAD", &fp).unwrap());

        // 2. Missing `.d` coverage refuses to produce a record.
        let empty_deps = BTreeMap::new();
        assert!(
            build_tier1_input_record(
                &home,
                &home,
                &closure,
                &empty_deps,
                &empty_deps,
                &empty_deps
            )
            .is_none()
        );

        // 3. Complete `.d` for clean committed files builds a valid record.
        let deps_dir = RustDirs::of(&home)
            .target()
            .join("x86_64-unknown-linux-gnu/debug/deps");
        std::fs::create_dir_all(&deps_dir).unwrap();
        let active_d = deps_dir.join("libmy_pkg-abcd.d");
        std::fs::write(&active_d, format!("out: {}\n", lib_rs.display())).unwrap();
        let dep_map = BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([active_d.clone()]))]);
        let record =
            build_tier1_input_record(&home, &home, &closure, &dep_map, &empty_deps, &empty_deps)
                .expect("complete clean dep-info should build provenance record");
        let rec_path = tier1_record_path(&home, &fp);
        std::fs::create_dir_all(rec_path.parent().unwrap()).unwrap();
        std::fs::write(&rec_path, serde_json::to_string_pretty(&record).unwrap()).unwrap();
        assert!(verify_tier1_provenance(&home, &home, "HEAD", &fp).unwrap());

        // 4. Different profile, strict flag, target triple, or resolved feature
        //    set produces a DIFFERENT fingerprint and cannot reuse this record.
        let fp_release = compute_tier1_fingerprint(
            &pkg_dir,
            &home,
            &home,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Release,
            false,
            &closure,
        )
        .unwrap();
        let fp_strict = compute_tier1_fingerprint(
            &pkg_dir,
            &home,
            &home,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            true,
            &closure,
        )
        .unwrap();
        assert_ne!(fp, fp_release);
        assert_ne!(fp, fp_strict);
        assert!(!verify_tier1_provenance(&home, &home, "HEAD", &fp_release).unwrap());
        assert!(!verify_tier1_provenance(&home, &home, "HEAD", &fp_strict).unwrap());

        closure
            .resolved_features
            .get_mut("my_pkg")
            .unwrap()
            .insert("extra".to_string());
        let fp_extra_feat = compute_tier1_fingerprint(
            &pkg_dir,
            &home,
            &home,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            false,
            &closure,
        )
        .unwrap();
        assert_ne!(fp, fp_extra_feat);
        assert!(!verify_tier1_provenance(&home, &home, "HEAD", &fp_extra_feat).unwrap());
        closure
            .resolved_features
            .get_mut("my_pkg")
            .unwrap()
            .remove("extra");

        // 5. Committing a source edit (e.g. adding `include_str!("../ext.txt")`)
        //    WITHOUT rebuilding invalidates the fingerprint even when `HEAD`
        //    equals the working tree and the old `.d` is still on disk.
        std::fs::write(
            &lib_rs,
            "pub fn x() -> &'static str { include_str!(\"../ext.txt\") }\n",
        )
        .unwrap();
        git(&["add", "pkg/lib.rs"]);
        git(&["commit", "--quiet", "-m", "add include_str without rebuild"]);
        let fp_after_commit = compute_tier1_fingerprint(
            &pkg_dir,
            &home,
            &home,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            false,
            &closure,
        )
        .unwrap();
        assert_ne!(fp, fp_after_commit);
        assert!(
            !verify_tier1_provenance(&home, &home, "HEAD", &fp_after_commit).unwrap(),
            "stale provenance from earlier commit must NOT satisfy new HEAD"
        );

        // 6. A gitignored `generated.rs` listed in `.d` fails verification vs HEAD.
        let gen_rs = pkg_dir.join("generated.rs");
        std::fs::write(&gen_rs, "pub const VAL: i64 = 1;\n").unwrap();
        std::fs::write(
            &active_d,
            format!("out: {} {}\n", lib_rs.display(), gen_rs.display()),
        )
        .unwrap();
        let rec_gen =
            build_tier1_input_record(&home, &home, &closure, &dep_map, &empty_deps, &empty_deps)
                .unwrap();
        let gen_fp = compute_tier1_fingerprint(
            &pkg_dir,
            &home,
            &home,
            "x86_64-unknown-linux-gnu",
            baml_db::manifest::RustProfile::Dev,
            false,
            &closure,
        )
        .unwrap();
        std::fs::write(
            tier1_record_path(&home, &gen_fp),
            serde_json::to_string_pretty(&rec_gen).unwrap(),
        )
        .unwrap();
        assert!(
            !verify_tier1_provenance(&home, &home, "HEAD", &gen_fp).unwrap(),
            "gitignored generated.rs in dep-info must fail verification against HEAD"
        );
        std::fs::remove_file(&gen_rs).unwrap();

        // 7. A symlink component in a `.d` watched path refuses to record provenance.
        #[cfg(unix)]
        {
            let outside_a = home.join("outside_a");
            std::fs::create_dir_all(&outside_a).unwrap();
            std::fs::write(outside_a.join("data.txt"), "a").unwrap();
            let link = pkg_dir.join("link_data.txt");
            std::os::unix::fs::symlink("../outside_a/data.txt", &link).unwrap();
            std::fs::write(
                &active_d,
                format!("out: {} {}\n", lib_rs.display(), link.display()),
            )
            .unwrap();
            assert!(
                build_tier1_input_record(
                    &home,
                    &home,
                    &closure,
                    &dep_map,
                    &empty_deps,
                    &empty_deps
                )
                .is_none(),
                "watched path traversing a symlink must refuse provenance"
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
    fn read_cargo_closure_is_always_read_only_without_mutating_lockfile() {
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

        // Even with default RustOptions (neither `--locked` nor `--offline`),
        // incremental discovery must remain strictly read-only and never create
        // `Cargo.lock` or hit the network.
        let closure = read_cargo_closure(
            &manifest,
            &dir,
            &crate::native_link::host_target_triple(),
            RustOptions::default(),
        );
        assert!(
            closure.is_none(),
            "read_cargo_closure must return None (DirtyAll) when Cargo.lock is missing/stale"
        );
        assert!(
            !lockfile.exists(),
            "read_cargo_closure must NOT retry without --locked and create Cargo.lock"
        );
    }

    #[test]
    fn read_cargo_closure_filters_other_platform_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let other_os_dep = dir.join("other_os_dep");
        std::fs::create_dir_all(other_os_dep.join("src")).unwrap();
        std::fs::write(
            other_os_dep.join("Cargo.toml"),
            "[package]\nname = \"other_os_dep\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(other_os_dep.join("src/lib.rs"), "pub fn y() -> i64 { 2 }\n").unwrap();

        let app = dir.join("app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(
            app.join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [target.'cfg(target_os = \"nonexistent_baml_os\")'.dependencies]\n\
             other_os_dep = { path = \"../other_os_dep\" }\n",
        )
        .unwrap();
        std::fs::write(app.join("src/lib.rs"), "pub fn x() -> i64 { 1 }\n").unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"app\", \"other_os_dep\"]\n",
        )
        .unwrap();

        let cargo = Cargo::find(RustOptions::default()).unwrap();
        let status = cargo
            .command(&dir)
            .args(["generate-lockfile", "--offline"])
            .status()
            .unwrap();
        assert!(status.success(), "cargo generate-lockfile failed");

        let closure = read_cargo_closure(
            &app.join("Cargo.toml"),
            &dir,
            &crate::native_link::host_target_triple(),
            RustOptions::default(),
        )
        .expect("read_cargo_closure should succeed offline with --filter-platform");
        assert!(
            closure.local_crate_names.contains("app"),
            "host package must be in closure: {:?}",
            closure.local_crate_names
        );
        assert!(
            !closure.local_crate_names.contains("other_os_dep"),
            "non-matching target_os dependency must be filtered out: {:?}",
            closure.local_crate_names
        );
        assert!(
            !closure.lockfile_packages.contains("other_os_dep"),
            "non-matching target_os dependency must not appear in lockfile_packages: {:?}",
            closure.lockfile_packages
        );
    }

    #[test]
    fn read_cargo_closure_excludes_dev_only_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        for (name, body) in [
            ("normal_helper", "pub fn n() -> i64 { 1 }\n"),
            ("build_helper", "pub fn b() -> i64 { 2 }\n"),
            ("dev_only_helper", "pub fn d() -> i64 { 3 }\n"),
        ] {
            let sub = dir.join(name);
            std::fs::create_dir_all(sub.join("src")).unwrap();
            std::fs::write(
                sub.join("Cargo.toml"),
                format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
            )
            .unwrap();
            std::fs::write(sub.join("src/lib.rs"), body).unwrap();
        }

        let app = dir.join("app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(
            app.join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [dependencies]\nnormal_helper = { path = \"../normal_helper\" }\n\n\
             [build-dependencies]\nbuild_helper = { path = \"../build_helper\" }\n\n\
             [dev-dependencies]\ndev_only_helper = { path = \"../dev_only_helper\" }\n",
        )
        .unwrap();
        std::fs::write(app.join("src/lib.rs"), "pub fn x() -> i64 { 1 }\n").unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"app\", \"normal_helper\", \"build_helper\", \"dev_only_helper\"]\n",
        )
        .unwrap();

        let cargo = Cargo::find(RustOptions::default()).unwrap();
        let status = cargo
            .command(&dir)
            .args(["generate-lockfile", "--offline"])
            .status()
            .unwrap();
        assert!(status.success(), "cargo generate-lockfile failed");

        let closure = read_cargo_closure(
            &app.join("Cargo.toml"),
            &dir,
            &crate::native_link::host_target_triple(),
            RustOptions::default(),
        )
        .expect("read_cargo_closure should succeed offline");
        assert!(closure.local_crate_names.contains("app"));
        assert!(closure.local_crate_names.contains("normal_helper"));
        assert!(closure.local_crate_names.contains("build_helper"));
        assert!(
            !closure.local_crate_names.contains("dev_only_helper"),
            "dev-only dependency must be excluded from local_crate_names: {:?}",
            closure.local_crate_names
        );
        assert!(
            !closure.lockfile_packages.contains("dev_only_helper"),
            "dev-only dependency must be excluded from lockfile_packages: {:?}",
            closure.lockfile_packages
        );
    }

    #[test]
    fn build_script_provenance_detects_watched_edits_unrebuilt_commits_and_env() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let pkg_dir = dir.join("app");
        let ext_file = dir.join("external.txt");
        let ext_dir = dir.join("ext_dir");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(pkg_dir.join("lib.rs"), "pub fn f() -> i64 { 1 }\n").unwrap();
        std::fs::write(pkg_dir.join("data.txt"), "local-v1\n").unwrap();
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

        let closure = CargoClosure {
            local_dirs: BTreeSet::from([pkg_dir.clone()]),
            sdk_dirs: BTreeSet::new(),
            sdk_crate_names: BTreeSet::new(),
            sdk_build_scripts: Vec::new(),
            local_crate_names: BTreeSet::from(["my_app".to_string()]),
            local_build_scripts: vec![(
                "my-app".to_string(),
                vec!["my_app".to_string()],
                pkg_dir.clone(),
            )],
            lockfile_packages: BTreeSet::from(["my-app".to_string()]),
            resolved_features: BTreeMap::new(),
        };

        let scratch = RustDirs::of(&pkg_dir).target().join("test_artifacts");
        std::fs::create_dir_all(&scratch).unwrap();
        let lib_d = scratch.join("libmy_app.d");
        let bs_d = scratch.join("build_script_build.d");
        let bs_out = scratch.join("output");
        std::fs::write(
            &lib_d,
            format!(
                "libmy_app.rlib: {}\n# env-dep:CARGO_PKG_VERSION=0.1.0\n# env-dep:MY_VAR=hello\n# env-dep:OUT_DIR=/tmp/out\n",
                pkg_dir.join("lib.rs").display()
            ),
        )
        .unwrap();
        std::fs::write(
            &bs_d,
            format!("build-script-build: {}\n", pkg_dir.join("lib.rs").display()),
        )
        .unwrap();
        std::fs::write(
            &bs_out,
            "cargo:rustc-env=MY_VAR=hello\ncargo:rerun-if-changed=../external.txt\ncargo::rerun-if-changed=../ext_dir\n",
        )
        .unwrap();

        let dep_map = BTreeMap::from([("my_app".to_string(), BTreeSet::from([lib_d.clone()]))]);
        let bs_dep_map = BTreeMap::from([("my_app".to_string(), BTreeSet::from([bs_d.clone()]))]);
        let bs_out_map = BTreeMap::from([("my_app".to_string(), BTreeSet::from([bs_out.clone()]))]);

        // 1. Clean build script + verified `rustc-env` + `OUT_DIR` produces a valid record.
        let rec =
            build_tier1_input_record(&pkg_dir, &dir, &closure, &dep_map, &bs_dep_map, &bs_out_map)
                .expect("clean build script with rustc-env should record provenance");
        let fp = "test_build_script_fp";
        let rec_path = tier1_record_path(&pkg_dir, fp);
        std::fs::create_dir_all(rec_path.parent().unwrap()).unwrap();
        std::fs::write(&rec_path, serde_json::to_string_pretty(&rec).unwrap()).unwrap();
        assert!(verify_tier1_provenance(&pkg_dir, &dir, "HEAD", fp).unwrap());

        // 2. Editing watched `../external.txt` marks dirty.
        std::fs::write(&ext_file, "v2").unwrap();
        assert!(!verify_tier1_provenance(&pkg_dir, &dir, "HEAD", fp).unwrap());

        // 3. Even COMMITTING the edited `../external.txt` WITHOUT rebuilding
        //    still fails verification because the build-time digest differs!
        git(&["add", "external.txt"]);
        git(&["commit", "--quiet", "-m", "edit external without rebuild"]);
        assert!(
            !verify_tier1_provenance(&pkg_dir, &dir, "HEAD", fp).unwrap(),
            "committed edit to build.rs-watched file without rebuild must invalidate provenance"
        );
        // Restore `external.txt` back to build-time contents and commit.
        std::fs::write(&ext_file, "v1").unwrap();
        git(&["add", "external.txt"]);
        git(&["commit", "--quiet", "-m", "restore external"]);
        assert!(verify_tier1_provenance(&pkg_dir, &dir, "HEAD", fp).unwrap());

        // 4. Adding a gitignored file inside watched `../ext_dir` marks dirty.
        std::fs::write(dir.join(".gitignore"), "ext_dir/ignored.txt\n").unwrap();
        std::fs::write(ext_dir.join("ignored.txt"), "secret").unwrap();
        assert!(!verify_tier1_provenance(&pkg_dir, &dir, "HEAD", fp).unwrap());
        std::fs::remove_file(ext_dir.join("ignored.txt")).unwrap();
        std::fs::remove_file(dir.join(".gitignore")).unwrap();

        // 5. Tracked edit hidden by `assume-unchanged` in watched `../ext_dir` marks dirty.
        git(&["update-index", "--assume-unchanged", "ext_dir/a.txt"]);
        std::fs::write(ext_dir.join("a.txt"), "edited-hidden").unwrap();
        assert!(!verify_tier1_provenance(&pkg_dir, &dir, "HEAD", fp).unwrap());
        git(&["update-index", "--no-assume-unchanged", "ext_dir/a.txt"]);
        std::fs::write(ext_dir.join("a.txt"), "one").unwrap();

        // 6. Deleting watched `../external.txt` marks dirty.
        std::fs::remove_file(&ext_file).unwrap();
        assert!(!verify_tier1_provenance(&pkg_dir, &dir, "HEAD", fp).unwrap());
        std::fs::write(&ext_file, "v1").unwrap();

        // 7. `build.rs` itself having `# env-dep:MY_VAR=...` must NOT inherit
        //    the library's `rustc-env` exemption.
        std::fs::write(
            &bs_d,
            format!(
                "build-script-build: {}\n# env-dep:MY_VAR=hello\n",
                pkg_dir.join("lib.rs").display()
            ),
        )
        .unwrap();
        assert!(
            build_tier1_input_record(&pkg_dir, &dir, &closure, &dep_map, &bs_dep_map, &bs_out_map,)
                .is_none(),
            "build.rs's own `# env-dep:` must NOT inherit library rustc-env exemption"
        );
        std::fs::write(
            &bs_d,
            format!("build-script-build: {}\n", pkg_dir.join("lib.rs").display()),
        )
        .unwrap();

        // 8. `rerun-if-env-changed=` refuses provenance.
        std::fs::write(&bs_out, "cargo::rerun-if-env-changed=MY_SECRET\n").unwrap();
        assert!(
            build_tier1_input_record(&pkg_dir, &dir, &closure, &dep_map, &bs_dep_map, &bs_out_map,)
                .is_none()
        );

        // 9. `build.rs` without any `rerun-if-changed=` tracks ALL package files
        //    via `default_tracked_dirs` (including in-package `data.txt`).
        std::fs::write(&bs_out, "cargo:rustc-env=MY_VAR=hello\n").unwrap();
        let default_rec =
            build_tier1_input_record(&pkg_dir, &dir, &closure, &dep_map, &bs_dep_map, &bs_out_map)
                .expect("default-tracked build.rs should record provenance");
        let default_fp = "test_default_tracked_fp";
        std::fs::write(
            tier1_record_path(&pkg_dir, default_fp),
            serde_json::to_string_pretty(&default_rec).unwrap(),
        )
        .unwrap();
        assert!(verify_tier1_provenance(&pkg_dir, &dir, "HEAD", default_fp).unwrap());
        std::fs::write(pkg_dir.join("data.txt"), "local-v2\n").unwrap();
        assert!(
            !verify_tier1_provenance(&pkg_dir, &dir, "HEAD", default_fp).unwrap(),
            "editing in-package data.txt without rerun-if-changed must mark dirty"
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
    fn dep_info_env_dep_lines_refuse_ambient_vars_and_are_not_parsed_as_paths() {
        let with_colon_env =
            "target/app.rlib: src/lib.rs\n# env-dep:MY_URL=http://a: b\n# env-dep:UNSET_VAR\n";
        assert_eq!(
            parse_dep_info_paths(with_colon_env),
            vec![PathBuf::from("src/lib.rs")]
        );

        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let src_dir = dir.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let lib_rs = src_dir.join("lib.rs");
        std::fs::write(&lib_rs, "pub fn f() -> &'static str { env!(\"MY_VAR\") }\n").unwrap();

        let dep_file = dir.join("libmy_pkg-abc.d");
        let closure = CargoClosure {
            local_dirs: BTreeSet::from([dir.clone()]),
            sdk_dirs: BTreeSet::new(),
            sdk_crate_names: BTreeSet::new(),
            sdk_build_scripts: Vec::new(),
            local_crate_names: BTreeSet::from(["my_pkg".to_string()]),
            local_build_scripts: Vec::new(),
            lockfile_packages: BTreeSet::from(["my_pkg".to_string()]),
            resolved_features: BTreeMap::new(),
        };
        let dep_map = BTreeMap::from([("my_pkg".to_string(), BTreeSet::from([dep_file.clone()]))]);
        let empty = BTreeMap::new();

        // Ambient env vars, user-configurable `CARGO_HOME`, and ambient
        // `OUT_DIR` (without a build script) must all refuse provenance.
        for var in ["MY_VAR=hello", "CARGO_HOME=/tmp/h", "OUT_DIR=/tmp/o"] {
            std::fs::write(
                &dep_file,
                format!("libmy_pkg.rlib: {}\n# env-dep:{var}\n", lib_rs.display()),
            )
            .unwrap();
            assert!(
                build_tier1_input_record(&dir, &dir, &closure, &dep_map, &empty, &empty).is_none(),
                "`# env-dep:{var}` must refuse Tier 1 provenance"
            );
        }

        // Narrow Cargo-synthesized manifest metadata stays clean.
        std::fs::write(
            &dep_file,
            format!(
                "libmy_pkg.rlib: {}\n# env-dep:CARGO_PKG_VERSION=0.1.0\n",
                lib_rs.display()
            ),
        )
        .unwrap();
        assert!(
            build_tier1_input_record(&dir, &dir, &closure, &dep_map, &empty, &empty).is_some(),
            "Cargo-synthesized manifest metadata should allow provenance"
        );
    }

    #[test]
    fn explicit_directory_watch_includes_target_subtree() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let assets = dir.join("assets");
        let target_sub = assets.join("target");
        std::fs::create_dir_all(&target_sub).unwrap();
        let mode_file = target_sub.join("mode.txt");
        std::fs::write(&mode_file, "old").unwrap();

        let before_watch = hash_watched_path(&assets, &dir, false).unwrap();
        let before_default = hash_watched_path(&assets, &dir, true).unwrap();
        let cutoff = SystemTime::now();
        std::thread::sleep(std::time::Duration::from_millis(20));

        std::fs::write(&mode_file, "new").unwrap();
        let after_watch = hash_watched_path(&assets, &dir, false).unwrap();
        let after_default = hash_watched_path(&assets, &dir, true).unwrap();

        assert_ne!(
            before_watch, after_watch,
            "explicit directory watch digest must include `target/` subtrees"
        );
        assert_eq!(
            before_default, after_default,
            "default crate-directory tracking should continue skipping `target/`"
        );
        assert!(
            !watched_path_unmodified_since(&assets, &dir, cutoff, false),
            "explicit directory watch write check must detect writes under `target/`"
        );
        assert!(
            watched_path_unmodified_since(&assets, &dir, cutoff, true),
            "default crate-directory write check should continue skipping `target/`"
        );

        // Adding an empty subdirectory inside an explicitly watched directory
        // must also change its fingerprint (e.g. build.rs reading directory entries).
        let before_empty = hash_watched_path(&assets, &dir, false).unwrap();
        std::fs::create_dir_all(assets.join("empty_child")).unwrap();
        let after_empty = hash_watched_path(&assets, &dir, false).unwrap();
        assert_ne!(
            before_empty, after_empty,
            "watched-directory fingerprint must include empty subdirectory entries"
        );
    }

    #[test]
    fn discovery_input_guard_detects_post_discovery_rust_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let pkg_dir = dir.join("app");
        let src_dir = pkg_dir.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            pkg_dir.join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        let lib_rs = src_dir.join("lib.rs");
        std::fs::write(&lib_rs, "pub fn x() -> i64 { 11 }\n").unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"app\"]\n",
        )
        .unwrap();

        let cargo = Cargo::find(RustOptions::default()).unwrap();
        let status = cargo
            .command(&dir)
            .args(["generate-lockfile", "--offline"])
            .status()
            .unwrap();
        assert!(status.success());

        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {:?}", out.stderr);
        };
        run_git(&["init", "-q"]);
        run_git(&["config", "user.email", "t@example.com"]);
        run_git(&["config", "user.name", "t"]);
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "init"]);

        let triple = crate::native_link::host_target_triple();
        let profile = baml_db::manifest::RustProfile::Release;
        let opts = RustOptions {
            locked: true,
            offline: true,
            ..RustOptions::default()
        };
        let dep_file = dir.join("libapp.d");
        std::fs::write(&dep_file, format!("libapp.rlib: {}\n", lib_rs.display())).unwrap();
        let dep_map = BTreeMap::from([("app".to_string(), BTreeSet::from([dep_file]))]);
        let empty = BTreeMap::new();
        let pkg = RustPackage {
            name: "app".to_string(),
            dir: pkg_dir.clone(),
            home: dir.clone(),
            crate_name: "app".to_string(),
            suffix: None,
            written: Vec::new(),
            generated_digest: None,
        };
        std::fs::create_dir_all(pkg.types().join("src")).unwrap();
        std::fs::write(pkg.types().join("src/lib.rs"), "// types\n").unwrap();
        std::fs::create_dir_all(pkg.connectors().join("src")).unwrap();
        std::fs::write(pkg.connectors().join("src/lib.rs"), "// connectors\n").unwrap();
        let prog_dir = RustDirs::of(&dir).program("prog_test");
        std::fs::create_dir_all(prog_dir.join("src")).unwrap();
        std::fs::write(prog_dir.join("Cargo.toml"), "[package]\nname = \"prog\"\n").unwrap();
        std::fs::write(prog_dir.join("src/lib.rs"), "// prog\n").unwrap();
        // Ensure `pre.started_at` is strictly after `lib.rs` was created.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let pre = snapshot_pre_build_state(
            &dir,
            std::slice::from_ref(&pkg),
            &prog_dir,
            &triple,
            profile,
            opts,
        )
        .expect("pre-build snapshot should succeed");
        let guards = verify_discovery_build_inputs(
            &dir,
            std::slice::from_ref(&pkg),
            std::slice::from_ref(&pkg),
            &prog_dir,
            &triple,
            profile,
            opts,
            &pre,
            None,
            &dep_map,
            &empty,
            &empty,
        );
        let guard = guards
            .get(&pkg_dir)
            .expect("unchanged discovery inputs should produce a guard");
        assert!(guard.still_matches(), "guard must match before edit");

        // Editing a generated crate during Cargo (even with identical length)
        // must fail post-build `generated_stamps` verification.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(pkg.types().join("src/lib.rs"), "// types\n").unwrap();
        let rejected = verify_discovery_build_inputs(
            &dir,
            std::slice::from_ref(&pkg),
            std::slice::from_ref(&pkg),
            &prog_dir,
            &triple,
            profile,
            opts,
            &pre,
            None,
            &dep_map,
            &empty,
            &empty,
        );
        assert!(
            rejected.is_empty(),
            "rewrite of generated crate during Cargo must reject verification"
        );

        // Editing a Rust source after discovery must invalidate the guard so
        // the runner falls back to running every test instead of pruning.
        std::fs::write(&lib_rs, "pub fn x() -> i64 { 22 }\n").unwrap();
        assert!(
            !guard.still_matches(),
            "guard must detect post-discovery Rust source edit"
        );
    }

    #[test]
    fn read_cargo_closure_keeps_transitive_deps_of_generated_crates() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let pkg_dir = dir.join("app");
        let gen_dir = RustDirs::of(&dir).generated().join("baml_app");
        let helper_dir = dir.join("transitive_dep");
        std::fs::create_dir_all(pkg_dir.join("src")).unwrap();
        std::fs::create_dir_all(gen_dir.join("src")).unwrap();
        std::fs::create_dir_all(helper_dir.join("src")).unwrap();

        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \".baml/rust/generated/baml_app\", \"transitive_dep\"]\n",
        )
        .unwrap();
        std::fs::write(
            pkg_dir.join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nbaml_app = { path = \"../.baml/rust/generated/baml_app\" }\n",
        )
        .unwrap();
        std::fs::write(pkg_dir.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
        std::fs::write(
            gen_dir.join("Cargo.toml"),
            "[package]\nname = \"baml_app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\ntransitive_dep = { path = \"../../../../transitive_dep\" }\n",
        )
        .unwrap();
        std::fs::write(gen_dir.join("src/lib.rs"), "pub fn g() {}\n").unwrap();
        std::fs::write(
            helper_dir.join("Cargo.toml"),
            "[package]\nname = \"transitive_dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(helper_dir.join("src/lib.rs"), "pub fn h() {}\n").unwrap();

        let cargo = Cargo::find(RustOptions::default()).unwrap();
        let status = cargo
            .command(&dir)
            .args(["generate-lockfile", "--offline"])
            .status()
            .unwrap();
        assert!(status.success());

        let triple = crate::native_link::host_target_triple();
        let closure = read_cargo_closure(
            &pkg_dir.join("Cargo.toml"),
            &dir,
            &triple,
            RustOptions::default(),
        )
        .expect("cargo metadata should succeed");

        assert!(
            !closure.local_dirs.contains(&gen_dir),
            "generated crate dir must remain excluded from local user-source dirs"
        );
        assert!(
            closure.lockfile_packages.contains("transitive_dep"),
            "transitive dependencies of generated/SDK crates must remain in lockfile_packages: {:?}",
            closure.lockfile_packages
        );
    }

    #[test]
    fn collect_sdk_package_ids_includes_sdk_siblings_but_excludes_external_user_crates() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let sdk_parent = root.join("sdk_install");
        let sdk_rt = sdk_parent.join("baml_native_rt");
        let sdk_sibling = sdk_parent.join("baml_type");
        let external_user = sdk_parent.join("unrelated_user_crate");
        std::fs::create_dir_all(&sdk_rt).unwrap();
        std::fs::create_dir_all(&sdk_sibling).unwrap();
        std::fs::create_dir_all(&external_user).unwrap();

        let rt_pkg = CargoPackage {
            id: "rt".to_string(),
            name: "baml_native_rt".to_string(),
            manifest_path: sdk_rt.join("Cargo.toml"),
            source: None,
            targets: Vec::new(),
        };
        let sibling_pkg = CargoPackage {
            id: "sib".to_string(),
            name: "baml_type".to_string(),
            manifest_path: sdk_sibling.join("Cargo.toml"),
            source: None,
            targets: Vec::new(),
        };
        let user_pkg = CargoPackage {
            id: "usr".to_string(),
            name: "unrelated_user_crate".to_string(),
            manifest_path: external_user.join("Cargo.toml"),
            source: None,
            targets: Vec::new(),
        };
        let pkg_by_id = HashMap::from([("rt", &rt_pkg), ("sib", &sibling_pkg), ("usr", &user_pkg)]);
        let deps_by_id = HashMap::from([("rt", vec!["sib"]), ("sib", vec![]), ("usr", vec![])]);

        let sdk_ids = collect_sdk_package_ids(&pkg_by_id, &deps_by_id, Some(&sdk_rt));
        assert!(sdk_ids.contains("rt"), "baml_native_rt must be SDK");
        assert!(
            sdk_ids.contains("sib"),
            "sibling crate reached from baml_native_rt must be SDK"
        );
        assert!(
            !sdk_ids.contains("usr"),
            "unrelated external crate not reached from baml_native_rt must stay user-owned"
        );

        // Verify `resolve_sdk_crate_dirs` finds `baml_native_rt` and its path sibling.
        std::fs::write(
            sdk_rt.join("Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\nversion = \"0.1.0\"\n\n[dependencies]\nbaml_type = { path = \"../baml_type\" }\n",
        )
        .unwrap();
        std::fs::write(
            sdk_sibling.join("Cargo.toml"),
            "[package]\nname = \"baml_type\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let resolved = resolve_sdk_crate_dirs(&sdk_rt).expect("should resolve SDK crate dirs");
        assert!(resolved.contains(&sdk_rt));
        assert!(resolved.contains(&sdk_sibling));
        assert!(!resolved.contains(&external_user));

        // Verify `sdk_dep_is_hashed_and_stamped` accepts normal SDK source files
        // while rejecting files under excluded `target/` directories or outside `sdk_dirs`.
        let sdk_src_file = sdk_rt.join("src/lib.rs");
        let sdk_target_file = sdk_rt.join("target/data.txt");
        let outside_file = external_user.join("shared.txt");
        std::fs::create_dir_all(sdk_src_file.parent().unwrap()).unwrap();
        std::fs::create_dir_all(sdk_target_file.parent().unwrap()).unwrap();
        std::fs::write(&sdk_src_file, "pub fn ok() {}\n").unwrap();
        std::fs::write(&sdk_target_file, "secret").unwrap();
        std::fs::write(&outside_file, "outside").unwrap();
        assert!(sdk_dep_is_hashed_and_stamped(&sdk_src_file, &resolved));
        assert!(
            !sdk_dep_is_hashed_and_stamped(&sdk_target_file, &resolved),
            "SDK target/ files are excluded from hashing/stamps and must be rejected"
        );
        assert!(
            !sdk_dep_is_hashed_and_stamped(&outside_file, &resolved),
            "files outside sdk_dirs must be rejected"
        );
    }
}
