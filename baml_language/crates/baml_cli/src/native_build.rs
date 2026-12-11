//! Shared native AOT build orchestration for `baml check/pack/run/test --native`.
//!
//! Coordinates two build paths behind one pipeline:
//! - **Pure-BAML fast path**: `LinkedMirProgram` -> `baml_cranelift::compile` ->
//!   `native_link::link_executable` against prebuilt `bex2_runtime` + reachable
//!   `std_*` static archives. Never invokes `cargo` or touches `baml_native/`.
//! - **BEP-092 Option A umbrella path**: when the compiled object references one
//!   or more user/dependency `rust` crates, synchronizes `baml_native/generated/`
//!   for every reachable package, builds a synthetic umbrella `staticlib` crate
//!   in a temporary directory (forwarding `[patch.*]` sections and pinning
//!   `rustc`), collects Cargo JSON `build-script-executed` link paths and
//!   quote-aware `native-static-libs`, and links everything in one pass.

#![allow(clippy::print_stderr)]

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::{BcuMeta, BcuModule};
use baml_cranelift::{CompileOptions, CompileRoots, PackMode, RuntimeProfile, TargetTriple};
use baml_db::{
    ProjectDatabase, SourceRoot,
    baml_compiler2_hir::package::{lang_roots, program_order, world_roots},
    baml_compiler2_hir_ty::{package_interface::export_interface, render::Viewpoint},
    baml_compiler2_mir::{BcuResolver, lower_package_local},
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use baml_rust_workspace::{
    CodegenOptions, RuntimeDepSpec, RustWorkspacePlan, UmbrellaCrateSpec, UmbrellaDep, build_plan,
    emit_workspace_from_plan, extract_patch_sections, generate_umbrella_crate,
    sync_workspace_to_disk,
};

use crate::{
    native_link::{self, ExtraLinkInputs, NativeOutputKind},
    reporter::Reporter,
};

const RUST_SDK_DIR_ENV: &str = "BAML_RUST_SDK_DIR";
const BAML_RUSTC_ENV: &str = "BAML_RUSTC";
const UMBRELLA_CRATE_NAME: &str = "baml_native_umbrella";
const DEFAULT_TOOLCHAIN_CHANNEL: &str = "1.91.1";
const MIN_RUSTC_VERSION: (u64, u64, u64) = (1, 91, 1);

/// Build profile controlling Cargo optimization for BEP-092 user Rust crates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeBuildProfile {
    /// Fast iteration (`baml run --native`, `baml test --native`): Cargo `dev` profile.
    Dev,
    /// Production artifact (`baml pack --native`): Cargo `--release` profile.
    Release,
}

/// Configuration for building a native executable via [`build_native_executable`].
pub(crate) struct NativeBuildConfig<'a> {
    pub target_triple: &'a str,
    pub profile: NativeBuildProfile,
    pub runtime_lib: Option<&'a Path>,
    pub std_lib_dir: Option<&'a Path>,
    pub allow_todo: bool,
    pub reporter: &'a Reporter,
}

/// Outcome of [`build_native_executable`].
#[derive(Debug)]
pub(crate) enum NativeBuildOutcome {
    /// Executable compiled and linked cleanly at `output_path`.
    Built {
        output_path: PathBuf,
        size_bytes: u64,
    },
    /// Brand-new `crates/<crate>/src/lib.rs` scaffold files were just written
    /// and `--allow-todo` was not set. Next-step instructions have already been
    /// written to `stderr`; the caller should exit with code `2`.
    Scaffolded {
        generated_dir: PathBuf,
        scaffolded_files: Vec<PathBuf>,
        scaffolded_crates: Vec<String>,
    },
}

/// Summary returned by [`sync_codegen_only`].
#[derive(Debug)]
pub(crate) struct CodegenSyncResult {
    pub generated_dir: PathBuf,
    pub scaffolded_crates: Vec<String>,
}

/// Resolved BEP-092 Rust SDK location and optional pinned toolchain channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedRustSdk {
    pub runtime_dep: RuntimeDepSpec,
    pub toolchain_channel: Option<String>,
}

struct OrdinaryPackageInfo {
    root: SourceRoot,
    canonical_name: String,
    native_dir: PathBuf,
    bcu: std::sync::Arc<BcuModule>,
    dep_metas: Vec<BcuMeta>,
}

/// Strictly read-only native validation for `baml check --native`.
///
/// Validates BEP-092 workspace plans in memory (never touching disk or invoking
/// `cargo`) and verifies Cranelift lowerability of all root-package items.
pub(crate) fn check_native_readonly(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
) -> Result<()> {
    // 1. Validate BEP-092 Rust workspace plans purely in memory (zero disk I/O).
    let packages = discover_ordinary_packages(db, root, Some(linked))?;
    let dry_opts = CodegenOptions::with_runtime_dep(RuntimeDepSpec::Version("0.0.0".to_string()));
    for pkg in &packages {
        let dep_refs: Vec<&BcuMeta> = pkg.dep_metas.iter().collect();
        let _ = build_plan(&pkg.canonical_name, &pkg.bcu, &dep_refs, &dry_opts).map_err(|e| {
            anyhow!(
                "invalid native Rust declaration in package `{}`: {e}",
                pkg.canonical_name
            )
        })?;
    }

    // 2. Verify Cranelift codegen in memory.
    let roots = CompileRoots::root_package(linked);
    let options = CompileOptions {
        opt_level: crate::project_session::CLI_OPT_LEVEL,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let target = TargetTriple::host();
    baml_cranelift::compile(linked, &roots, None, &target, &options)
        .map_err(|e| anyhow!("native compilation check failed: {e}"))?;
    Ok(())
}

/// Materialize `baml_native/generated/` (and missing scaffolds) for every
/// ordinary package in the project that declares user `rust` items, without
/// running Cranelift, Cargo, or linking.
pub(crate) fn sync_codegen_only(
    db: &ProjectDatabase,
    root: SourceRoot,
) -> Result<CodegenSyncResult> {
    let packages = discover_ordinary_packages(db, root, None)?;
    let sdk = resolve_rust_sdk()?;
    let opts = CodegenOptions::with_runtime_dep(sdk.runtime_dep);

    let mut primary_generated_dir: Option<PathBuf> = None;
    let mut scaffolded_crates: Vec<String> = Vec::new();

    for pkg in &packages {
        let dep_refs: Vec<&BcuMeta> = pkg.dep_metas.iter().collect();
        let plan = build_plan(&pkg.canonical_name, &pkg.bcu, &dep_refs, &opts).map_err(|e| {
            anyhow!(
                "failed to plan native Rust workspace for package `{}`: {e}",
                pkg.canonical_name
            )
        })?;
        if plan.crates.is_empty() {
            continue;
        }
        let ws = emit_workspace_from_plan(&plan, &opts);
        let report = sync_workspace_to_disk(&pkg.native_dir, &ws).with_context(|| {
            format!(
                "failed to synchronize native workspace at {}",
                pkg.native_dir.display()
            )
        })?;
        if primary_generated_dir.is_none() || pkg.root == root {
            primary_generated_dir = Some(pkg.native_dir.join("generated"));
        }
        for crate_name in scaffolded_crate_names(&report.scaffolded) {
            if !scaffolded_crates.contains(&crate_name) {
                scaffolded_crates.push(crate_name);
            }
        }
    }

    let generated_dir =
        primary_generated_dir.unwrap_or_else(|| root.path(db).join("baml_native/generated"));
    Ok(CodegenSyncResult {
        generated_dir,
        scaffolded_crates,
    })
}

/// Compile `linked` with Cranelift and link a standalone native executable at
/// `output_path`, automatically selecting either the pure-BAML fast path or the
/// BEP-092 Option A Cargo umbrella path.
pub(crate) fn build_native_executable(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    pack_mode: &PackMode,
    output_path: &Path,
    config: &NativeBuildConfig<'_>,
) -> Result<NativeBuildOutcome> {
    build_native_artifact(
        db,
        root,
        linked,
        roots,
        Some(pack_mode),
        output_path,
        NativeOutputKind::Executable,
        config,
    )
}

/// Compile `linked` with Cranelift and link a standalone native executable or
/// shared library (`output_kind`) at `output_path`, automatically selecting
/// either the pure-BAML fast path or the BEP-092 Option A Cargo umbrella path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_native_artifact(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    pack_mode: Option<&PackMode>,
    output_path: &Path,
    output_kind: NativeOutputKind,
    config: &NativeBuildConfig<'_>,
) -> Result<NativeBuildOutcome> {
    // 1. Compile BAML MIR -> in-memory native `.o` object.
    //    For `SharedLibrary`, `pack_mode` is `None` so `baml_cranelift` emits
    //    `PACK_MODE_LIBRARY` without a C `main` entrypoint.
    let options = CompileOptions {
        opt_level: crate::project_session::CLI_OPT_LEVEL,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let cranelift_target = TargetTriple(config.target_triple.to_string());
    let native_obj = baml_cranelift::compile(linked, roots, pack_mode, &cranelift_target, &options)
        .map_err(|e| anyhow!("native compilation failed: {e}"))?;

    let needed_user_crates = native_obj.needed_user_rust_crates();
    if needed_user_crates.is_empty() {
        // Pure-BAML fast path: zero Cargo invocations, never touches `baml_native/`.
        let runtime_lib =
            native_link::resolve_runtime_lib(config.runtime_lib, config.target_triple)?;
        let std_libs = native_link::resolve_std_libs(
            native_obj.needed_rust_crates.iter().map(String::as_str),
            config.std_lib_dir,
            &runtime_lib,
            config.target_triple,
        )?;
        native_link::link_native_artifact(
            &native_obj,
            &runtime_lib,
            &std_libs,
            &ExtraLinkInputs::default(),
            output_path,
            config.target_triple,
            output_kind,
            config.profile == NativeBuildProfile::Release,
        )?;
        let size_bytes = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
        return Ok(NativeBuildOutcome::Built {
            output_path: output_path.to_path_buf(),
            size_bytes,
        });
    }

    // 2. BEP-092 Option A path: sync every reachable package declaring user `rust` items.
    let packages = discover_ordinary_packages(db, root, Some(linked))?;
    let sdk = resolve_rust_sdk()?;
    let opts = CodegenOptions::with_runtime_dep(sdk.runtime_dep.clone());

    let mut needed_by_pkg: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for needed in &needed_user_crates {
        needed_by_pkg
            .entry(needed.package_name.as_str())
            .or_default()
            .insert(needed.crate_name.as_str());
    }

    let mut umbrella_deps: Vec<UmbrellaDep> = Vec::new();
    let mut synced_manifests: Vec<(String, PathBuf)> = Vec::new();
    let mut scaffolded_lib_files: Vec<PathBuf> = Vec::new();
    let mut scaffolded_crates: Vec<String> = Vec::new();
    let mut primary_native_dir: Option<PathBuf> = None;
    let mut root_lockfile: Option<PathBuf> = None;
    let mut matched_pkgs: BTreeSet<&str> = BTreeSet::new();

    for pkg in &packages {
        let Some(wanted_crates) = needed_by_pkg.get(pkg.canonical_name.as_str()) else {
            continue;
        };
        matched_pkgs.insert(pkg.canonical_name.as_str());

        let dep_refs: Vec<&BcuMeta> = pkg.dep_metas.iter().collect();
        let plan = build_plan(&pkg.canonical_name, &pkg.bcu, &dep_refs, &opts).map_err(|e| {
            anyhow!(
                "failed to plan native Rust workspace for package `{}`: {e}",
                pkg.canonical_name
            )
        })?;
        let ws = emit_workspace_from_plan(&plan, &opts);
        let report = sync_workspace_to_disk(&pkg.native_dir, &ws).with_context(|| {
            format!(
                "failed to synchronize native workspace at {}",
                pkg.native_dir.display()
            )
        })?;

        if primary_native_dir.is_none() || pkg.root == root {
            primary_native_dir = Some(pkg.native_dir.clone());
        }
        if pkg.root == root {
            let lock = pkg.native_dir.join("Cargo.lock");
            if lock.is_file() {
                root_lockfile = Some(lock);
            }
        }

        for rel in &report.scaffolded {
            if is_scaffold_lib_rs(rel) {
                scaffolded_lib_files.push(pkg.native_dir.join(rel));
            }
        }
        for crate_name in scaffolded_crate_names(&report.scaffolded) {
            if !scaffolded_crates.contains(&crate_name) {
                scaffolded_crates.push(crate_name);
            }
        }

        collect_umbrella_deps(&plan, &pkg.native_dir, wanted_crates, &mut umbrella_deps)?;
        synced_manifests.push((
            pkg.canonical_name.clone(),
            pkg.native_dir.join("Cargo.toml"),
        ));
    }

    for pkg_name in needed_by_pkg.keys() {
        if !matched_pkgs.contains(pkg_name) {
            anyhow::bail!(
                "compiled program requires native Rust crate(s) from package `{pkg_name}`, \
                 but no matching ordinary package source root was found in the workspace"
            );
        }
    }

    let primary_native_dir =
        primary_native_dir.unwrap_or_else(|| root.path(db).join("baml_native"));

    // Fresh-scaffold early stop (Review Fix #10): avoid compiling brand-new `todo!()`
    // stubs unless `--allow-todo` was explicitly passed.
    if !scaffolded_lib_files.is_empty() && !config.allow_todo {
        print_scaffolded_next_steps(&scaffolded_lib_files);
        return Ok(NativeBuildOutcome::Scaffolded {
            generated_dir: primary_native_dir.join("generated"),
            scaffolded_files: scaffolded_lib_files,
            scaffolded_crates,
        });
    }

    // Resolve runtime & stdlib archives before invoking Cargo so missing toolchain
    // archives fail fast instead of after a Rust build.
    let runtime_lib = native_link::resolve_runtime_lib(config.runtime_lib, config.target_triple)?;
    let std_libs = native_link::resolve_std_libs(
        native_obj.needed_rust_crates.iter().map(String::as_str),
        config.std_lib_dir,
        &runtime_lib,
        config.target_triple,
    )?;

    // Merge `[patch.*]` sections from all synced `baml_native/Cargo.toml` files.
    let patch_sections = collect_and_merge_patches(&synced_manifests)?;

    // Build synthetic umbrella `staticlib` in a temporary directory.
    config.reporter.spin("Compiling", "native Rust extensions");
    let target_dir = primary_native_dir.join("target");
    let extras = build_umbrella_staticlib(
        &umbrella_deps,
        patch_sections,
        root_lockfile.as_deref(),
        &target_dir,
        sdk.toolchain_channel.as_deref(),
        config.target_triple,
        config.profile,
        output_kind,
    )?;

    native_link::link_native_artifact(
        &native_obj,
        &runtime_lib,
        &std_libs,
        &extras,
        output_path,
        config.target_triple,
        output_kind,
        config.profile == NativeBuildProfile::Release,
    )?;

    let size_bytes = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
    Ok(NativeBuildOutcome::Built {
        output_path: output_path.to_path_buf(),
        size_bytes,
    })
}

fn collect_umbrella_deps(
    plan: &RustWorkspacePlan,
    native_dir: &Path,
    wanted_crates: &BTreeSet<&str>,
    out: &mut Vec<UmbrellaDep>,
) -> Result<()> {
    for &crate_name in wanted_crates {
        let crate_plan = plan.crates.get(crate_name).ok_or_else(|| {
            anyhow!(
                "native Rust crate `{crate_name}` in package `{}` was referenced by codegen \
                 but missing from workspace plan",
                plan.pkg_name
            )
        })?;
        let glue_dir = native_dir
            .join("generated")
            .join(format!("glue_{}", crate_plan.crate_name));
        out.push(UmbrellaDep {
            package_name: crate_plan.glue_pkg_name.clone(),
            path: glue_dir,
        });
    }
    Ok(())
}

fn is_scaffold_lib_rs(rel: &Path) -> bool {
    let mut comps = rel.components();
    let Some(first) = comps.next() else {
        return false;
    };
    if first.as_os_str() != "crates" {
        return false;
    }
    let rest: Vec<_> = comps.map(|c| c.as_os_str()).collect();
    rest.len() == 3 && rest[1] == "src" && rest[2] == "lib.rs"
}

fn scaffolded_crate_names(scaffolded: &[PathBuf]) -> Vec<String> {
    let mut names = Vec::new();
    for rel in scaffolded {
        if is_scaffold_lib_rs(rel)
            && let Some(crate_name) = rel.components().nth(1).and_then(|c| c.as_os_str().to_str())
        {
            names.push(crate_name.to_string());
        }
    }
    names
}

fn print_scaffolded_next_steps(files: &[PathBuf]) {
    eprintln!("Scaffolded new native Rust implementation file(s):");
    for file in files {
        eprintln!("  - {}", file.display());
    }
    eprintln!(
        "\nNext steps:\n  \
         1. Implement the `todo!()` stub(s) in the file(s) above.\n  \
         2. Re-run this command to compile and link your native binary.\n  \
         (Pass `--allow-todo` to build immediately with panicking `todo!()` stubs.)"
    );
}

/// Discover every ordinary (non-stdlib) package reachable from `root`, pairing
/// it with its exact canonical package display name matching `baml_cranelift`
/// (`program.package(pkg_idx).display_name`), its `.bcu`, and its dependency
/// `.bmeta`s.
fn discover_ordinary_packages(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: Option<&LinkedMirProgram>,
) -> Result<Vec<OrdinaryPackageInfo>> {
    let viewpoint = Viewpoint::user_facing(db, root);
    let mut raw_roots = Vec::new();
    for &pkg in world_roots(db, root) {
        if pkg != root && pkg.files(db).is_empty() {
            continue;
        }
        raw_roots.push(pkg);
    }

    let ordered_roots = program_order(db, root, &raw_roots);
    let lang = lang_roots(db);

    let mut out = Vec::new();
    for (idx, pkg_root) in ordered_roots.into_iter().enumerate() {
        if lang.package_of(pkg_root).is_some() {
            continue;
        }
        // Match `baml_cranelift`'s exact canonical package name (`program.package(pkg_idx).display_name`).
        let canonical_name = linked
            .and_then(|prog| prog.packages.get(idx))
            .filter(|lp| matches!(lp.kind, PackageKind::Ordinary))
            .map(|lp| lp.display_name.as_str().to_string())
            .unwrap_or_else(|| viewpoint.display_label(pkg_root).as_str().to_string());

        let bcu = lower_package_local(db, pkg_root, baml_db::baml_compiler2_emit::OptLevel::Zero)
            .as_ref()
            .map_err(|err| anyhow!("failed to lower package `{canonical_name}` to BCU: {err}"))?
            .clone();
        let dep_metas = collect_dep_metas(db, pkg_root, &bcu)?;
        let native_dir = pkg_root.path(db).join("baml_native");

        out.push(OrdinaryPackageInfo {
            root: pkg_root,
            canonical_name,
            native_dir,
            bcu,
            dep_metas,
        });
    }
    Ok(out)
}

/// Resolve every dependency entry in `bcu.dependencies` to its [`BcuMeta`] from `db`.
fn collect_dep_metas(
    db: &ProjectDatabase,
    pkg_root: SourceRoot,
    bcu: &BcuModule,
) -> Result<Vec<BcuMeta>> {
    if bcu.dependencies.is_empty() {
        return Ok(Vec::new());
    }
    let resolver = BcuResolver::new(db, pkg_root, bcu)
        .map_err(|err| anyhow!("failed to resolve BCU dependencies: {err}"))?;
    let metas = resolver
        .dependency_roots()
        .iter()
        .map(|&dep_root| export_interface(db, dep_root))
        .collect();
    Ok(metas)
}

/// Resolve the BEP-092 Rust SDK directory containing `baml_native_rt`.
///
/// Resolution order:
/// 1. `BAML_RUST_SDK_DIR` environment variable
/// 2. `$BAML_TOOLCHAIN_DIR/rust/`
/// 3. `<exe_dir>/../rust/`
/// 4. `$BAML_HOME/toolchains/<VER>/rust/` (and `dev/rust/` fallback)
/// 5. Local BAML repo checkout (`baml_language/`)
pub(crate) fn resolve_rust_sdk() -> Result<ResolvedRustSdk> {
    let env_dir = non_empty_os_var(RUST_SDK_DIR_ENV).map(PathBuf::from);
    let toolchain_dir = native_link::baml_toolchain_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let baml_home = native_link::baml_home_dir();
    let manifest_dir = option_env!("CARGO_MANIFEST_DIR").map(PathBuf::from);
    resolve_rust_sdk_with_toolchain(
        env_dir.as_deref(),
        toolchain_dir.as_deref(),
        exe_dir.as_deref(),
        baml_home.as_deref(),
        manifest_dir.as_deref(),
    )
}

#[cfg(test)]
fn resolve_rust_sdk_with(
    env_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Result<ResolvedRustSdk> {
    resolve_rust_sdk_with_toolchain(env_dir, None, exe_dir, baml_home, manifest_dir)
}

fn resolve_rust_sdk_with_toolchain(
    env_dir: Option<&Path>,
    toolchain_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Result<ResolvedRustSdk> {
    let mut searched = Vec::new();

    if let Some(dir) = env_dir {
        if let Some(sdk) = inspect_sdk_dir(dir) {
            return Ok(sdk);
        }
        anyhow::bail!(
            "Rust SDK directory `{}` (from `{RUST_SDK_DIR_ENV}`) does not contain \
             `baml_native_rt/Cargo.toml` or `crates/baml_native_rt/Cargo.toml`.",
            dir.display()
        );
    }
    searched.push(format!(
        "environment variable `{RUST_SDK_DIR_ENV}` (not set)"
    ));

    if let Some(tc) = toolchain_dir {
        let tc_rust = tc.join("rust");
        if let Some(sdk) = inspect_sdk_dir(&tc_rust) {
            return Ok(sdk);
        }
        searched.push(format!(
            "BAML_TOOLCHAIN_DIR rust SDK (`{}`)",
            tc_rust.display()
        ));
    }

    if let Some(exe) = exe_dir
        && let Some(parent) = exe.parent()
    {
        let rel_rust = parent.join("rust");
        if let Some(sdk) = inspect_sdk_dir(&rel_rust) {
            return Ok(sdk);
        }
        searched.push(format!(
            "toolchain rust SDK beside executable (`{}`)",
            rel_rust.display()
        ));
    }

    if let Some(home) = baml_home {
        let ver = baml_version::CANONICAL_VERSION;
        for (label, subdir) in [
            (format!("BAML_HOME toolchain rust SDK ({ver})"), ver),
            ("BAML_HOME dev toolchain rust SDK".to_string(), "dev"),
        ] {
            let home_rust = home.join("toolchains").join(subdir).join("rust");
            if let Some(sdk) = inspect_sdk_dir(&home_rust) {
                return Ok(sdk);
            }
            searched.push(format!("{label} (`{}`)", home_rust.display()));
        }
    }

    // Local BAML repo checkout fallback: walk ancestors of `exe_dir`, then
    // compile-time `CARGO_MANIFEST_DIR`.
    if let Some(exe) = exe_dir {
        for ancestor in exe.ancestors() {
            if let Some(sdk) = inspect_repo_checkout(ancestor) {
                return Ok(sdk);
            }
        }
    }
    if let Some(manifest) = manifest_dir {
        for ancestor in manifest.ancestors() {
            if let Some(sdk) = inspect_repo_checkout(ancestor) {
                return Ok(sdk);
            }
        }
    }

    let searched_list = searched
        .into_iter()
        .map(|s| format!("  - {s}"))
        .collect::<Vec<_>>()
        .join("\n");
    anyhow::bail!(
        "could not locate the BAML Rust SDK (`baml_native_rt`).\n\
         Searched:\n\
         {searched_list}\n\
         Install a BAML native toolchain or set `{RUST_SDK_DIR_ENV}` to a directory \
         containing `baml_native_rt/`."
    )
}

fn inspect_sdk_dir(dir: &Path) -> Option<ResolvedRustSdk> {
    if dir.join("baml_native_rt/Cargo.toml").is_file() {
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let channel = read_toolchain_channel(&canonical)
            .or_else(|| canonical.parent().and_then(read_toolchain_channel));
        return Some(ResolvedRustSdk {
            runtime_dep: RuntimeDepSpec::SdkSymlink(canonical),
            toolchain_channel: channel,
        });
    }
    inspect_repo_checkout(dir)
}

fn inspect_repo_checkout(dir: &Path) -> Option<ResolvedRustSdk> {
    let rt_dir = dir.join("crates/baml_native_rt");
    if rt_dir.join("Cargo.toml").is_file() {
        let canonical_rt = fs::canonicalize(&rt_dir).unwrap_or(rt_dir);
        let channel = read_toolchain_channel(dir);
        // Repo-dev checkout's `baml_native_rt/Cargo.toml` inherits `{ workspace = true }`
        // from `baml_language/Cargo.toml`, so use a direct path rather than a symlink
        // inside `generated/.sdk` so Cargo always discovers `baml_language/Cargo.toml`.
        return Some(ResolvedRustSdk {
            runtime_dep: RuntimeDepSpec::Path(canonical_rt),
            toolchain_channel: channel,
        });
    }
    None
}

fn read_toolchain_channel(dir: &Path) -> Option<String> {
    let path = dir.join("rust-toolchain.toml");
    let content = fs::read_to_string(path).ok()?;
    let value: toml::Value = toml::from_str(&content).ok()?;
    value
        .get("toolchain")?
        .get("channel")?
        .as_str()
        .map(str::to_string)
}

/// Extract and merge `[patch.*]` sections from all synced `baml_native/Cargo.toml`
/// manifests, resolving relative `path` patches against each source manifest's
/// directory and returning a clear error if two packages patch the same crate
/// with conflicting specifications.
fn collect_and_merge_patches(manifests: &[(String, PathBuf)]) -> Result<Option<String>> {
    let mut entries = Vec::new();
    for (pkg_name, manifest_path) in manifests {
        if !manifest_path.is_file() {
            continue;
        }
        let text = fs::read_to_string(manifest_path)
            .with_context(|| format!("failed to read {}", manifest_path.display()))?;
        if let Some(patch_toml) = extract_patch_sections(&text) {
            entries.push((pkg_name.as_str(), manifest_path.parent(), patch_toml));
        }
    }
    merge_patch_sections(&entries)
}

fn resolve_patch_dep_path(dep_val: &mut toml::Value, manifest_dir: Option<&Path>) {
    let Some(dir) = manifest_dir else {
        return;
    };
    let Some(table) = dep_val.as_table_mut() else {
        return;
    };
    let Some(toml::Value::String(raw_path)) = table.get_mut("path") else {
        return;
    };
    let path = Path::new(raw_path.as_str());
    if !path.is_relative() {
        return;
    }
    let joined = dir.join(path);
    let abs = fs::canonicalize(&joined).unwrap_or_else(|_| {
        if joined.is_absolute() {
            joined
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(&joined))
                .unwrap_or(joined)
        }
    });
    #[cfg(windows)]
    {
        *raw_path = abs.to_string_lossy().replace('\\', "/");
    }
    #[cfg(not(windows))]
    {
        *raw_path = abs.to_string_lossy().into_owned();
    }
}

fn merge_patch_sections(entries: &[(&str, Option<&Path>, String)]) -> Result<Option<String>> {
    if entries.is_empty() {
        return Ok(None);
    }

    // Map: source_name -> dep_name -> (owning_pkg_name, toml::Value)
    let mut merged: BTreeMap<String, BTreeMap<String, (String, toml::Value)>> = BTreeMap::new();

    for (pkg_name, manifest_dir, patch_toml) in entries {
        let parsed: toml::Table = toml::from_str(patch_toml).with_context(|| {
            format!("failed to parse `[patch.*]` section in package `{pkg_name}`")
        })?;
        let Some(toml::Value::Table(patch_root)) = parsed.get("patch") else {
            continue;
        };
        for (source, source_val) in patch_root {
            let toml::Value::Table(deps) = source_val else {
                anyhow::bail!(
                    "invalid `[patch.{source}]` in package `{pkg_name}`: expected a TOML table"
                );
            };
            let source_entry = merged.entry(source.clone()).or_default();
            for (dep_name, dep_val) in deps {
                let mut resolved_val = dep_val.clone();
                resolve_patch_dep_path(&mut resolved_val, *manifest_dir);
                if let Some((prev_pkg, prev_val)) = source_entry.get(dep_name) {
                    if *prev_val != resolved_val {
                        anyhow::bail!(
                            "conflicting `[patch.{source}].{dep_name}` between packages \
                             `{prev_pkg}` and `{pkg_name}`"
                        );
                    }
                } else {
                    source_entry.insert(dep_name.clone(), ((*pkg_name).to_string(), resolved_val));
                }
            }
        }
    }

    if merged.is_empty() {
        return Ok(None);
    }

    let mut patch_table = toml::Table::new();
    for (source, deps) in merged {
        let mut source_table = toml::Table::new();
        for (dep_name, (_, val)) in deps {
            source_table.insert(dep_name, val);
        }
        patch_table.insert(source, toml::Value::Table(source_table));
    }
    let mut root_table = toml::Table::new();
    root_table.insert("patch".to_string(), toml::Value::Table(patch_table));
    let rendered =
        toml::to_string(&root_table).context("failed to serialize merged `[patch.*]` sections")?;
    Ok(Some(rendered))
}

/// Configure pinned `rustc` for the umbrella build:
/// - If `rustup` is on `PATH` (and `BAML_RUSTC` is unset), write
///   `rust-toolchain.toml` into `umbrella_dir` using `sdk_channel` or `"1.91.1"`.
/// - Otherwise, validate `BAML_RUSTC` or `PATH` `rustc --version >= 1.91.1`
///   and return the resolved `rustc` path.
fn configure_rust_toolchain(
    umbrella_dir: &Path,
    sdk_channel: Option<&str>,
) -> Result<Option<PathBuf>> {
    let explicit_rustc = non_empty_os_var(BAML_RUSTC_ENV).map(PathBuf::from);
    if explicit_rustc.is_none() && find_executable_in_path("rustup").is_some() {
        let channel = sdk_channel.unwrap_or(DEFAULT_TOOLCHAIN_CHANNEL);
        let toolchain_toml = format!("[toolchain]\nchannel = \"{channel}\"\n");
        fs::write(umbrella_dir.join("rust-toolchain.toml"), toolchain_toml)
            .context("failed to write umbrella rust-toolchain.toml")?;
        return Ok(None);
    }

    let rustc_bin = match explicit_rustc {
        Some(path) => path,
        None => find_executable_in_path("rustc").ok_or_else(|| {
            anyhow!(
                "could not find `rustup` or `rustc` on PATH.\n\
                 Building BAML projects with native `rust` declarations requires Rust >= {}.{}.{}.\n\
                 Install rustup from https://rustup.rs or set `{BAML_RUSTC_ENV}` to a `rustc` binary.",
                MIN_RUSTC_VERSION.0,
                MIN_RUSTC_VERSION.1,
                MIN_RUSTC_VERSION.2,
            )
        })?,
    };

    let output = Command::new(&rustc_bin)
        .arg("--version")
        .output()
        .with_context(|| format!("failed to run `{} --version`", rustc_bin.display()))?;
    if !output.status.success() {
        anyhow::bail!(
            "`{} --version` failed: {}",
            rustc_bin.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = parse_rustc_version(&stdout).ok_or_else(|| {
        anyhow!(
            "could not parse rustc version from `{}`: `{}`",
            rustc_bin.display(),
            stdout.trim()
        )
    })?;
    if version < MIN_RUSTC_VERSION {
        anyhow::bail!(
            "found `rustc {}.{}.{}` at `{}`, but BAML native Rust extensions require \
             `rustc >= {}.{}.{}`.\n\
             Upgrade Rust or install rustup from https://rustup.rs.",
            version.0,
            version.1,
            version.2,
            rustc_bin.display(),
            MIN_RUSTC_VERSION.0,
            MIN_RUSTC_VERSION.1,
            MIN_RUSTC_VERSION.2,
        );
    }
    Ok(Some(rustc_bin))
}

fn parse_rustc_version(version_output: &str) -> Option<(u64, u64, u64)> {
    let token = version_output.split_whitespace().nth(1)?;
    let core = token.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let path_var = non_empty_os_var("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// Compute Cargo's target-specific env var prefix for `target_triple`, e.g.
/// `x86_64-unknown-linux-musl` -> `CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL`.
fn cargo_target_env_prefix(target_triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}",
        target_triple.to_ascii_uppercase().replace('-', "_")
    )
}

fn expected_umbrella_archive_path(
    cargo_target_dir: &Path,
    cross_target: Option<&str>,
    target_triple: &str,
    profile: NativeBuildProfile,
) -> PathBuf {
    let profile_dir = match profile {
        NativeBuildProfile::Dev => "debug",
        NativeBuildProfile::Release => "release",
    };
    let filename = if native_link::is_windows_msvc(target_triple) {
        format!("{UMBRELLA_CRATE_NAME}.lib")
    } else {
        format!("lib{UMBRELLA_CRATE_NAME}.a")
    };
    match cross_target {
        Some(triple) => cargo_target_dir
            .join(triple)
            .join(profile_dir)
            .join(filename),
        None => cargo_target_dir.join(profile_dir).join(filename),
    }
}

fn ensure_pic_in_rustflags(existing: Option<&str>) -> String {
    match existing {
        Some(flags) if !flags.trim().is_empty() => {
            if flags.contains("relocation-model=") {
                flags.to_string()
            } else {
                format!("{flags} -C relocation-model=pic")
            }
        }
        _ => "-C relocation-model=pic".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_umbrella_staticlib(
    deps: &[UmbrellaDep],
    patch_sections: Option<String>,
    seed_lockfile: Option<&Path>,
    cargo_target_dir: &Path,
    sdk_channel: Option<&str>,
    target_triple: &str,
    profile: NativeBuildProfile,
    output_kind: NativeOutputKind,
) -> Result<ExtraLinkInputs> {
    let umbrella_tmp = tempfile::Builder::new()
        .prefix("baml-umbrella-")
        .tempdir()
        .context("failed to create temporary umbrella directory")?;

    // Note: `bex2_runtime`'s `entry` feature is a no-op (C `main` is emitted
    // only by `baml_cranelift` when `pack_mode.is_some()`), so the synthetic
    // umbrella `staticlib` never carries an entrypoint for `SharedLibrary`.
    let spec = UmbrellaCrateSpec {
        crate_name: UMBRELLA_CRATE_NAME.to_string(),
        deps: deps.to_vec(),
        patch_sections,
    };
    generate_umbrella_crate(umbrella_tmp.path(), &spec)
        .context("failed to generate umbrella staticlib crate")?;

    let explicit_rustc = configure_rust_toolchain(umbrella_tmp.path(), sdk_channel)?;

    if let Some(lockfile) = seed_lockfile
        && lockfile.is_file()
    {
        let _ = fs::copy(lockfile, umbrella_tmp.path().join("Cargo.lock"));
    }

    let host_triple = native_link::host_target_triple();
    let cross_target = (target_triple != host_triple).then_some(target_triple);

    // Try `--offline` first so cached/air-gapped builds never hit the network;
    // fall back to online only if Cargo failed due to offline resolution.
    let first = run_cargo_umbrella(
        umbrella_tmp.path(),
        cargo_target_dir,
        explicit_rustc.as_deref(),
        cross_target,
        target_triple,
        profile,
        output_kind,
        true,
    )?;

    let output = if first.status.success() {
        first
    } else if should_retry_online(&first.stderr) {
        run_cargo_umbrella(
            umbrella_tmp.path(),
            cargo_target_dir,
            explicit_rustc.as_deref(),
            cross_target,
            target_triple,
            profile,
            output_kind,
            false,
        )?
    } else {
        first
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.trim().is_empty() {
            eprintln!("{}", stderr.trim_end());
        }
        anyhow::bail!(
            "failed to compile native Rust extension(s) (cargo exited with {})",
            output
                .status
                .code()
                .map_or_else(|| "signal".to_string(), |c| c.to_string())
        );
    }

    let fallback_archive =
        expected_umbrella_archive_path(cargo_target_dir, cross_target, target_triple, profile);
    parse_cargo_umbrella_output_with_fallback(
        &output.stdout,
        &output.stderr,
        Some(&fallback_archive),
    )
}

#[allow(clippy::too_many_arguments)]
fn run_cargo_umbrella(
    umbrella_dir: &Path,
    cargo_target_dir: &Path,
    explicit_rustc: Option<&Path>,
    cross_target: Option<&str>,
    target_triple: &str,
    profile: NativeBuildProfile,
    output_kind: NativeOutputKind,
    offline: bool,
) -> Result<std::process::Output> {
    let mut cmd = Command::new("cargo");
    cmd.arg("rustc")
        .arg("--manifest-path")
        .arg(umbrella_dir.join("Cargo.toml"))
        .arg("--lib")
        .arg("--message-format=json-render-diagnostics");
    if profile == NativeBuildProfile::Release {
        cmd.arg("--release");
    }
    if let Some(triple) = cross_target {
        cmd.args(["--target", triple]);
        // Configure target-scoped Cargo env vars (`CARGO_TARGET_<TRIPLE>_*`)
        // without touching global `RUSTFLAGS` so host `build.rs` scripts and
        // proc-macros continue to compile for the host cleanly.
        let prefix = cargo_target_env_prefix(triple);
        let linker_env = format!("{prefix}_LINKER");
        if non_empty_os_var(&linker_env).is_none()
            && native_link::is_linux(triple)
            && let Ok(lld) = native_link::resolve_baml_lld()
        {
            cmd.env(&linker_env, lld);
        }
    }
    // For Linux shared libraries, ensure the umbrella `staticlib` compiles
    // position-independent code via target-scoped `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`
    // (never global `RUSTFLAGS`).
    if output_kind == NativeOutputKind::SharedLibrary && native_link::is_linux(target_triple) {
        let prefix = cargo_target_env_prefix(target_triple);
        let rustflags_env = format!("{prefix}_RUSTFLAGS");
        let existing = non_empty_os_var(&rustflags_env).and_then(|v| v.into_string().ok());
        cmd.env(&rustflags_env, ensure_pic_in_rustflags(existing.as_deref()));
    }
    if offline {
        cmd.arg("--offline");
    }
    cmd.args(["--", "--print=native-static-libs"])
        .current_dir(umbrella_dir)
        .env("CARGO_TARGET_DIR", cargo_target_dir);
    if let Some(rustc) = explicit_rustc {
        cmd.env("RUSTC", rustc);
    }
    cmd.output().context("failed to invoke `cargo rustc`")
}

fn should_retry_online(stderr_bytes: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr_bytes);
    // Never retry online if rustc emitted a real Rust compile error.
    if stderr.contains("error[E") || stderr.contains("aborting due to") {
        return false;
    }
    stderr.contains("offline")
        || stderr.contains("network")
        || stderr.contains("no matching package")
        || stderr.contains("failed to select a version")
        || stderr.contains("failed to get")
        || stderr.contains("failed to load source")
}

#[cfg(test)]
fn parse_cargo_umbrella_output(
    stdout_bytes: &[u8],
    stderr_bytes: &[u8],
) -> Result<ExtraLinkInputs> {
    parse_cargo_umbrella_output_with_fallback(stdout_bytes, stderr_bytes, None)
}

fn parse_cargo_umbrella_output_with_fallback(
    stdout_bytes: &[u8],
    stderr_bytes: &[u8],
    fallback_archive: Option<&Path>,
) -> Result<ExtraLinkInputs> {
    let stdout = String::from_utf8_lossy(stdout_bytes);
    let mut archive_path: Option<PathBuf> = None;
    let mut lib_dirs: Vec<PathBuf> = Vec::new();
    let mut framework_dirs: Vec<PathBuf> = Vec::new();
    let mut native_static_libs: Vec<String> = Vec::new();
    let mut seen_lib_dirs: HashSet<PathBuf> = HashSet::new();
    let mut seen_framework_dirs: HashSet<PathBuf> = HashSet::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        match msg.get("reason").and_then(serde_json::Value::as_str) {
            Some("compiler-artifact") => {
                let is_umbrella = msg
                    .get("target")
                    .and_then(|t| t.get("name"))
                    .and_then(serde_json::Value::as_str)
                    == Some(UMBRELLA_CRATE_NAME);
                let is_staticlib = msg
                    .get("target")
                    .and_then(|t| t.get("crate_types"))
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("staticlib")));
                if is_umbrella
                    && is_staticlib
                    && let Some(filenames) =
                        msg.get("filenames").and_then(serde_json::Value::as_array)
                {
                    for f in filenames {
                        if let Some(s) = f.as_str()
                            && (s.ends_with(".a") || s.ends_with(".lib"))
                        {
                            archive_path = Some(PathBuf::from(s));
                        }
                    }
                }
            }
            Some("build-script-executed") => {
                if let Some(paths) = msg
                    .get("linked_paths")
                    .and_then(serde_json::Value::as_array)
                {
                    for entry in paths {
                        let Some(raw) = entry.as_str() else {
                            continue;
                        };
                        if let Some(fw) = raw.strip_prefix("framework=") {
                            let dir = PathBuf::from(fw);
                            if seen_framework_dirs.insert(dir.clone()) {
                                framework_dirs.push(dir);
                            }
                        } else if let Some(native) = raw
                            .strip_prefix("native=")
                            .or_else(|| raw.strip_prefix("all="))
                        {
                            let dir = PathBuf::from(native);
                            if seen_lib_dirs.insert(dir.clone()) {
                                lib_dirs.push(dir);
                            }
                        } else if raw.starts_with("crate=") || raw.starts_with("dependency=") {
                            // Rust rlib search directories — not native C library paths.
                        } else {
                            let dir = PathBuf::from(raw);
                            if seen_lib_dirs.insert(dir.clone()) {
                                lib_dirs.push(dir);
                            }
                        }
                    }
                }
            }
            Some("compiler-message") => {
                let text = msg
                    .get("message")
                    .and_then(|m| m.get("message"))
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| {
                        msg.get("message")
                            .and_then(|m| m.get("rendered"))
                            .and_then(serde_json::Value::as_str)
                    });
                if let Some(text) = text
                    && let Some(rest) = text.split_once("native-static-libs:").map(|(_, r)| r)
                {
                    native_static_libs.extend(native_link::parse_native_static_libs(rest));
                }
            }
            _ => {}
        }
    }

    // Fallback: capture `native-static-libs:` from stderr if Cargo emitted it there
    // instead of as a JSON compiler-message.
    if native_static_libs.is_empty() {
        let stderr = String::from_utf8_lossy(stderr_bytes);
        for line in stderr.lines() {
            if let Some((_, rest)) = line.split_once("native-static-libs:") {
                native_static_libs.extend(native_link::parse_native_static_libs(rest));
            }
        }
    }

    let archive = archive_path
        .or_else(|| fallback_archive.filter(|p| p.is_file()).map(Path::to_path_buf))
        .ok_or_else(|| {
            anyhow!(
                "cargo succeeded but did not report a staticlib artifact for `{UMBRELLA_CRATE_NAME}`"
            )
        })?;

    Ok(ExtraLinkInputs {
        archives: vec![archive],
        lib_dirs,
        framework_dirs,
        native_static_libs,
    })
}

fn non_empty_os_var(name: &str) -> Option<OsString> {
    baml_env::os_var(name).filter(|value| match value.to_str() {
        Some(s) => !s.trim().is_empty(),
        None => !value.is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rustc_version_handles_release_and_prerelease() {
        assert_eq!(
            parse_rustc_version("rustc 1.91.1 (ed61e7d7e 2025-11-07)"),
            Some((1, 91, 1))
        );
        assert_eq!(
            parse_rustc_version("rustc 1.98.0-nightly (deadbeef 2026-08-18)"),
            Some((1, 98, 0))
        );
        assert_eq!(parse_rustc_version("not rustc"), None);
    }

    #[test]
    fn merge_patch_sections_merges_disjoint_and_rejects_conflicts() {
        let a = (
            "pkg_a",
            None,
            "[patch.crates-io]\nfoo = { path = \"/tmp/foo\" }\n".to_string(),
        );
        let b = (
            "pkg_b",
            None,
            "[patch.crates-io]\nbar = { path = \"/tmp/bar\" }\n".to_string(),
        );
        let merged = merge_patch_sections(&[a.clone(), b]).unwrap().unwrap();
        assert!(merged.contains("foo"), "{merged}");
        assert!(merged.contains("bar"), "{merged}");

        // Identical patches across packages merge cleanly.
        let same = merge_patch_sections(&[a.clone(), ("pkg_c", None, a.2.clone())])
            .unwrap()
            .unwrap();
        assert!(same.contains("foo"), "{same}");

        // Conflicting patches for the same crate error clearly.
        let conflict = (
            "pkg_d",
            None,
            "[patch.crates-io]\nfoo = { path = \"/tmp/other_foo\" }\n".to_string(),
        );
        let err = merge_patch_sections(&[a, conflict]).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("conflicting"), "{msg}");
        assert!(msg.contains("pkg_a"), "{msg}");
        assert!(msg.contains("pkg_d"), "{msg}");
    }

    #[test]
    fn collect_and_merge_patches_resolves_relative_paths_and_preserves_git_patches() {
        let tmp = tempfile::tempdir().unwrap();
        let shared_foo = tmp.path().join("shared_foo");
        fs::create_dir_all(&shared_foo).unwrap();
        let pkg_a_dir = tmp.path().join("pkg_a/baml_native");
        let pkg_b_dir = tmp.path().join("sub/pkg_b/baml_native");
        fs::create_dir_all(&pkg_a_dir).unwrap();
        fs::create_dir_all(&pkg_b_dir).unwrap();

        let manifest_a = pkg_a_dir.join("Cargo.toml");
        let manifest_b = pkg_b_dir.join("Cargo.toml");
        fs::write(
            &manifest_a,
            "[workspace]\nmembers = []\n\n[patch.crates-io]\nfoo = { path = \"../../shared_foo\" }\nbar = { git = \"https://example.com/bar.git\", branch = \"main\" }\n",
        )
        .unwrap();
        fs::write(
            &manifest_b,
            "[workspace]\nmembers = []\n\n[patch.crates-io]\nfoo = { path = \"../../../shared_foo\" }\n",
        )
        .unwrap();

        let merged = collect_and_merge_patches(&[
            ("pkg_a".to_string(), manifest_a),
            ("pkg_b".to_string(), manifest_b),
        ])
        .unwrap()
        .unwrap();

        let expected_foo_path = fs::canonicalize(&shared_foo).unwrap();
        #[cfg(windows)]
        let expected_foo = expected_foo_path.to_string_lossy().replace('\\', "/");
        #[cfg(not(windows))]
        let expected_foo = expected_foo_path.to_string_lossy().into_owned();
        assert!(merged.contains(&expected_foo), "{merged}");
        assert!(
            merged.contains("https://example.com/bar.git"),
            "non-path patch must be preserved: {merged}"
        );
        assert!(
            !merged.contains("../../shared_foo"),
            "relative patch path must be resolved: {merged}"
        );
    }

    #[test]
    fn parse_cargo_umbrella_output_extracts_artifact_paths_and_libs() {
        let json_stdout = concat!(
            r#"{"reason":"build-script-executed","linked_paths":["native=/opt/custom/lib","framework=/Library/Frameworks","dependency=/tmp/deps"]}"#,
            "\n",
            r#"{"reason":"compiler-message","message":{"level":"note","message":"native-static-libs: -framework Security -liconv \"C:\\Program Files\\foo.lib\""}}"#,
            "\n",
            r#"{"reason":"compiler-artifact","target":{"name":"baml_native_umbrella","crate_types":["staticlib"]},"filenames":["/tmp/target/release/libbaml_native_umbrella.a"]}"#,
            "\n",
        );

        let extras = parse_cargo_umbrella_output(json_stdout.as_bytes(), b"").unwrap();
        assert_eq!(
            extras.archives,
            vec![PathBuf::from(
                "/tmp/target/release/libbaml_native_umbrella.a"
            )]
        );
        assert_eq!(extras.lib_dirs, vec![PathBuf::from("/opt/custom/lib")]);
        assert_eq!(
            extras.framework_dirs,
            vec![PathBuf::from("/Library/Frameworks")]
        );
        assert_eq!(
            extras.native_static_libs,
            vec![
                "-framework",
                "Security",
                "-liconv",
                r"C:\Program Files\foo.lib"
            ]
        );
    }

    #[test]
    fn resolve_rust_sdk_prefers_symlink_for_standalone_and_path_for_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let standalone = tmp.path().join("sdk_rust");
        fs::create_dir_all(standalone.join("baml_native_rt")).unwrap();
        fs::write(
            standalone.join("baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();
        fs::write(
            standalone.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.91.1\"\n",
        )
        .unwrap();

        let sdk = resolve_rust_sdk_with(Some(&standalone), None, None, None).unwrap();
        assert!(matches!(sdk.runtime_dep, RuntimeDepSpec::SdkSymlink(_)));
        assert_eq!(sdk.toolchain_channel.as_deref(), Some("1.91.1"));

        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join("crates/baml_native_rt")).unwrap();
        fs::write(
            repo.join("crates/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();
        fs::write(
            repo.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.98.0\"\n",
        )
        .unwrap();

        let sdk = resolve_rust_sdk_with(Some(&repo), None, None, None).unwrap();
        assert!(matches!(sdk.runtime_dep, RuntimeDepSpec::Path(_)));
        assert_eq!(sdk.toolchain_channel.as_deref(), Some("1.98.0"));
    }

    #[test]
    fn is_scaffold_lib_rs_matches_only_user_crate_lib_rs() {
        assert!(is_scaffold_lib_rs(Path::new("crates/default/src/lib.rs")));
        assert!(is_scaffold_lib_rs(Path::new("crates/fast/src/lib.rs")));
        assert!(!is_scaffold_lib_rs(Path::new("crates/default/Cargo.toml")));
        assert!(!is_scaffold_lib_rs(Path::new(
            "generated/glue_default/src/lib.rs"
        )));
        assert!(!is_scaffold_lib_rs(Path::new("Cargo.toml")));
    }

    #[test]
    fn cargo_target_env_prefix_formats_triples_for_cargo() {
        assert_eq!(
            cargo_target_env_prefix("x86_64-unknown-linux-musl"),
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL"
        );
        assert_eq!(
            cargo_target_env_prefix("aarch64-unknown-linux-gnu"),
            "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU"
        );
    }

    #[test]
    fn expected_umbrella_archive_path_uses_triple_subdir_when_cross_compiling() {
        let target_dir = Path::new("/tmp/baml_native/target");
        assert_eq!(
            expected_umbrella_archive_path(
                target_dir,
                Some("x86_64-unknown-linux-musl"),
                "x86_64-unknown-linux-musl",
                NativeBuildProfile::Release,
            ),
            PathBuf::from(
                "/tmp/baml_native/target/x86_64-unknown-linux-musl/release/libbaml_native_umbrella.a"
            )
        );
        assert_eq!(
            expected_umbrella_archive_path(
                target_dir,
                None,
                "aarch64-apple-darwin",
                NativeBuildProfile::Dev,
            ),
            PathBuf::from("/tmp/baml_native/target/debug/libbaml_native_umbrella.a")
        );
        assert_eq!(
            expected_umbrella_archive_path(
                target_dir,
                Some("x86_64-pc-windows-msvc"),
                "x86_64-pc-windows-msvc",
                NativeBuildProfile::Release,
            ),
            PathBuf::from(
                "/tmp/baml_native/target/x86_64-pc-windows-msvc/release/baml_native_umbrella.lib"
            )
        );
    }

    #[test]
    fn ensure_pic_in_rustflags_appends_without_duplicating() {
        assert_eq!(ensure_pic_in_rustflags(None), "-C relocation-model=pic");
        assert_eq!(
            ensure_pic_in_rustflags(Some("-C target-cpu=generic")),
            "-C target-cpu=generic -C relocation-model=pic"
        );
        assert_eq!(
            ensure_pic_in_rustflags(Some("-C relocation-model=static")),
            "-C relocation-model=static"
        );
    }

    #[test]
    fn resolve_rust_sdk_honors_toolchain_dir_and_dev_baml_home() {
        let tmp = tempfile::tempdir().unwrap();
        let tc = tmp.path().join("tc");
        fs::create_dir_all(tc.join("rust/baml_native_rt")).unwrap();
        fs::write(
            tc.join("rust/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();

        let sdk = resolve_rust_sdk_with_toolchain(None, Some(&tc), None, None, None).unwrap();
        assert!(matches!(sdk.runtime_dep, RuntimeDepSpec::SdkSymlink(_)));

        let home = tmp.path().join("home");
        fs::create_dir_all(home.join("toolchains/dev/rust/baml_native_rt")).unwrap();
        fs::write(
            home.join("toolchains/dev/rust/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();
        let sdk = resolve_rust_sdk_with_toolchain(None, None, None, Some(&home), None).unwrap();
        assert!(matches!(sdk.runtime_dep, RuntimeDepSpec::SdkSymlink(_)));
    }
}
