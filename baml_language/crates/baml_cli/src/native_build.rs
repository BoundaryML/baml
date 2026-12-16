//! Shared native AOT build orchestration for `baml check/pack/run/test --native`.
//!
//! Coordinates two build paths behind one pipeline:
//! - **Pure-BAML fast path**: `LinkedMirProgram` -> `baml_cranelift::compile` ->
//!   `native_link::link_native_artifact` against prebuilt `bex2_runtime` + reachable
//!   `std_*` static archives. Never invokes `cargo` or touches `baml_native/`.
//! - **BEP-092 Option A umbrella path**: when the compiled object references one
//!   or more user/dependency `rust` crates, synchronizes `baml_native/generated/`
//!   for every reachable package, builds a synthetic umbrella `staticlib` crate
//!   in a deterministic staging directory (forwarding `[patch.*]` sections and
//!   pinning `rustc`), collects Cargo JSON `build-script-executed` link paths
//!   and quote-aware `native-static-libs` in a single pass, and links everything.

#![allow(clippy::print_stderr)]

use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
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
    emit_workspace_from_plan, generate_umbrella_crate, sync_workspace_to_disk,
};
use sha2::{Digest, Sha256};

use crate::{
    native_link::{self, ExtraLinkInputs, NativeOutputKind, ToolchainEnv},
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
    /// Display name matching `baml_cranelift`'s `NeededRustCrate::package_name`
    /// (`"user"` for the root workspace package, edge/self name for deps).
    canonical_name: String,
    /// Stable Cargo package identifier derived from `[package].name` so a
    /// package's `baml_native/` Cargo manifests stay identical whether it is
    /// built standalone or depended on by another BAML package.
    workspace_pkg_name: String,
    native_dir: PathBuf,
    bcu: Arc<BcuModule>,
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
        let _ =
            build_plan(&pkg.workspace_pkg_name, &pkg.bcu, &dep_refs, &dry_opts).map_err(|e| {
                anyhow!(
                    "invalid native Rust declaration in package `{}`: {e}",
                    pkg.workspace_pkg_name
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

/// Plan and synchronize `pkg`'s `baml_native/` workspace to disk, returning the
/// resolved plan and newly scaffolded relative file paths (or `Ok(None)` when
/// `skip_empty` is `true`, the package declares no native Rust crates, and no
/// existing `baml_native/generated/` directory needs pruning).
fn plan_and_sync_package(
    pkg: &OrdinaryPackageInfo,
    opts: &CodegenOptions,
    skip_empty: bool,
) -> Result<Option<(RustWorkspacePlan, Vec<PathBuf>)>> {
    let dep_refs: Vec<&BcuMeta> = pkg.dep_metas.iter().collect();
    let plan = build_plan(&pkg.workspace_pkg_name, &pkg.bcu, &dep_refs, opts).map_err(|e| {
        anyhow!(
            "failed to plan native Rust workspace for package `{}`: {e}",
            pkg.workspace_pkg_name
        )
    })?;
    if skip_empty && plan.crates.is_empty() && !pkg.native_dir.join("generated").exists() {
        return Ok(None);
    }
    let ws = emit_workspace_from_plan(&plan, opts);
    let report = sync_workspace_to_disk(&pkg.native_dir, &ws).with_context(|| {
        format!(
            "failed to synchronize native workspace at {}",
            pkg.native_dir.display()
        )
    })?;
    Ok(Some((plan, report.scaffolded)))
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
        let Some((_, scaffolded)) = plan_and_sync_package(pkg, &opts, true)? else {
            continue;
        };
        if primary_generated_dir.is_none() || pkg.root == root {
            primary_generated_dir = Some(pkg.native_dir.join("generated"));
        }
        for crate_name in scaffolded_crate_names(&scaffolded) {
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
    let options = CompileOptions {
        opt_level: crate::project_session::CLI_OPT_LEVEL,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let cranelift_target = TargetTriple(config.target_triple.to_string());
    let artifact_label = match output_kind {
        NativeOutputKind::Executable => "binary",
        NativeOutputKind::SharedLibrary => "shared library",
    };

    // 1. Fast reachability analysis (<5ms) on the already-verified program to
    //    see which user/dependency Rust crates are needed before codegen.
    let needed_user_crates = baml_cranelift::reachable_user_rust_crates(linked, roots);
    let (native_obj, runtime_lib, extras) = if needed_user_crates.is_empty() {
        // Pure-BAML fast path: zero Cargo invocations, never touches `baml_native/`.
        config
            .reporter
            .spin("Compiling", format!("BAML ({})", config.target_triple));
        let native_obj =
            baml_cranelift::compile(linked, roots, pack_mode, &cranelift_target, &options)
                .map_err(|e| anyhow!("compilation failed: {e}"))?;
        let runtime_lib =
            native_link::resolve_runtime_lib(config.runtime_lib, config.target_triple)?;
        (native_obj, runtime_lib, ExtraLinkInputs::default())
    } else {
        // 2. Sync every reachable package declaring user `rust` items (fast, <100ms).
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
        let mut extension_labels: Vec<String> = Vec::new();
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

            let (plan, scaffolded) =
                plan_and_sync_package(pkg, &opts, false)?.expect("skip_empty is false");

            if primary_native_dir.is_none() || pkg.root == root {
                primary_native_dir = Some(pkg.native_dir.clone());
            }
            if pkg.root == root {
                let lock = pkg.native_dir.join("Cargo.lock");
                if lock.is_file() {
                    root_lockfile = Some(lock);
                }
            }

            for rel in &scaffolded {
                if let Some(crate_name) = scaffold_lib_rs_crate_name(rel)
                    && wanted_crates.contains(crate_name)
                {
                    scaffolded_lib_files.push(pkg.native_dir.join(rel));
                    if !scaffolded_crates.iter().any(|c| c == crate_name) {
                        scaffolded_crates.push(crate_name.to_string());
                    }
                }
            }

            collect_umbrella_deps(&plan, &pkg.native_dir, wanted_crates, &mut umbrella_deps)?;
            for &crate_name in wanted_crates {
                if crate_name == "default" {
                    extension_labels.push(pkg.workspace_pkg_name.clone());
                } else {
                    extension_labels.push(format!("{}::{crate_name}", pkg.workspace_pkg_name));
                }
            }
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

        // Fresh-scaffold early stop: avoid compiling brand-new `todo!()` stubs
        // unless `--allow-todo` was explicitly passed.
        if !scaffolded_lib_files.is_empty() && !config.allow_todo {
            print_scaffolded_next_steps(&scaffolded_lib_files);
            return Ok(NativeBuildOutcome::Scaffolded {
                generated_dir: primary_native_dir.join("generated"),
                scaffolded_files: scaffolded_lib_files,
                scaffolded_crates,
            });
        }

        // Resolve runtime archive & `[patch.*]` tables before forking parallel builds.
        let runtime_lib =
            native_link::resolve_runtime_lib(config.runtime_lib, config.target_triple)?;
        let patch_sections = collect_and_merge_patches(&synced_manifests)?;

        // 3. Run BAML machine-code compilation and Cargo Rust builds IN PARALLEL.
        //    Both kick off strictly after BAML checking/lowering succeeded.
        extension_labels.sort();
        extension_labels.dedup();
        config.reporter.spin(
            "Compiling",
            format!(
                "BAML + Rust crates ({}) in parallel",
                extension_labels.join(", ")
            ),
        );
        let target_dir = primary_native_dir.join("target");
        let (native_obj_res, extras_res) = std::thread::scope(|s| {
            let baml_handle = s.spawn(|| {
                baml_cranelift::compile(linked, roots, pack_mode, &cranelift_target, &options)
                    .map_err(|e| anyhow!("compilation failed: {e}"))
            });
            let cargo_res = build_umbrella_staticlib(
                &umbrella_deps,
                patch_sections,
                root_lockfile.as_deref(),
                &target_dir,
                sdk.toolchain_channel.as_deref(),
                config.target_triple,
                config.profile,
                output_kind,
                config.reporter,
            );
            let baml_res = baml_handle
                .join()
                .unwrap_or_else(|_| Err(anyhow!("BAML compilation thread panicked")));
            (baml_res, cargo_res)
        });
        (native_obj_res?, runtime_lib, extras_res?)
    };

    let std_libs = native_link::resolve_std_libs(
        native_obj.needed_rust_crates.iter().map(String::as_str),
        config.std_lib_dir,
        &runtime_lib,
        config.target_triple,
    )?;

    config.reporter.spin(
        "Linking",
        format!("{artifact_label} ({})", config.target_triple),
    );
    native_link::link_native_artifact(
        &native_obj,
        &runtime_lib,
        &std_libs,
        &extras,
        output_path,
        config.target_triple,
        output_kind,
        config.profile == NativeBuildProfile::Release,
        native_link::LinkSymbols::Strip,
    )?;

    let size_bytes = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
    Ok(NativeBuildOutcome::Built {
        output_path: output_path.to_path_buf(),
        size_bytes,
    })
}

/// Compile `linked` with `baml_wasm::compile_object` and link a standalone
/// `.wasm` module at `output_wasm`, automatically reusing the BEP-092 Option A
/// Cargo umbrella pipeline (`--target wasm32-unknown-unknown`) in parallel
/// whenever the program reaches user/dependency Rust crates.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_wasm_linked_module(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    pack_mode: Option<&baml_wasm::PackMode>,
    output_wasm: &Path,
    config: &NativeBuildConfig<'_>,
    run_wasm_opt: bool,
) -> Result<NativeBuildOutcome> {
    let wasm_opts = baml_wasm::CompileOptions {
        opt_level: crate::project_session::CLI_OPT_LEVEL,
        profile: baml_wasm::RuntimeProfile::Release,
        emit_names: config.profile == NativeBuildProfile::Dev,
        preemption_polls: true,
        export_functions: false,
    };
    let wasm_target = native_link::WASM_TARGET_TRIPLE;

    let host_image = baml_wasm::reaches_runtime_compile(linked, roots)
        .then(|| build_wasm_host_image(db, root, linked));
    let compile_wasm_obj = || match &host_image {
        Some(image) => baml_wasm::compile_object_with_image(
            linked,
            roots,
            pack_mode,
            &wasm_opts,
            image.clone(),
        ),
        None => baml_wasm::compile_object(linked, roots, pack_mode, &wasm_opts),
    };

    let needed_user_crates = baml_cranelift::reachable_user_rust_crates(linked, roots);
    let (wasm_obj, runtime_lib, extras) = if needed_user_crates.is_empty() {
        config
            .reporter
            .spin("Compiling", format!("BAML ({wasm_target})"));
        let wasm_obj = compile_wasm_obj().map_err(|e| anyhow!("wasm compilation failed: {e}"))?;
        let runtime_lib = native_link::resolve_wasm_runtime_lib(config.runtime_lib)?;
        (wasm_obj, runtime_lib, ExtraLinkInputs::default())
    } else {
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
        let mut extension_labels: Vec<String> = Vec::new();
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

            let (plan, scaffolded) =
                plan_and_sync_package(pkg, &opts, false)?.expect("skip_empty is false");

            if primary_native_dir.is_none() || pkg.root == root {
                primary_native_dir = Some(pkg.native_dir.clone());
            }
            if pkg.root == root {
                let lock = pkg.native_dir.join("Cargo.lock");
                if lock.is_file() {
                    root_lockfile = Some(lock);
                }
            }

            for rel in &scaffolded {
                if let Some(crate_name) = scaffold_lib_rs_crate_name(rel)
                    && wanted_crates.contains(crate_name)
                {
                    scaffolded_lib_files.push(pkg.native_dir.join(rel));
                    if !scaffolded_crates.iter().any(|c| c == crate_name) {
                        scaffolded_crates.push(crate_name.to_string());
                    }
                }
            }

            collect_umbrella_deps(&plan, &pkg.native_dir, wanted_crates, &mut umbrella_deps)?;
            for &crate_name in wanted_crates {
                if crate_name == "default" {
                    extension_labels.push(pkg.workspace_pkg_name.clone());
                } else {
                    extension_labels.push(format!("{}::{crate_name}", pkg.workspace_pkg_name));
                }
            }
            synced_manifests.push((
                pkg.canonical_name.clone(),
                pkg.native_dir.join("Cargo.toml"),
            ));
        }

        for pkg_name in needed_by_pkg.keys() {
            if !matched_pkgs.contains(pkg_name) {
                anyhow::bail!(
                    "compiled program requires Rust crate(s) from package `{pkg_name}`, \
                     but no matching ordinary package source root was found in the workspace"
                );
            }
        }

        let primary_native_dir =
            primary_native_dir.unwrap_or_else(|| root.path(db).join("baml_native"));

        if !scaffolded_lib_files.is_empty() && !config.allow_todo {
            print_scaffolded_next_steps(&scaffolded_lib_files);
            return Ok(NativeBuildOutcome::Scaffolded {
                generated_dir: primary_native_dir.join("generated"),
                scaffolded_files: scaffolded_lib_files,
                scaffolded_crates,
            });
        }

        let runtime_lib = native_link::resolve_wasm_runtime_lib(config.runtime_lib)?;
        let patch_sections = collect_and_merge_patches(&synced_manifests)?;

        extension_labels.sort();
        extension_labels.dedup();
        config.reporter.spin(
            "Compiling",
            format!(
                "BAML + Rust crates ({}) for {wasm_target} in parallel",
                extension_labels.join(", ")
            ),
        );
        let target_dir = primary_native_dir.join("target");
        let (wasm_obj_res, extras_res) = std::thread::scope(|s| {
            let baml_handle =
                s.spawn(|| compile_wasm_obj().map_err(|e| anyhow!("wasm compilation failed: {e}")));
            let cargo_res = build_umbrella_staticlib(
                &umbrella_deps,
                patch_sections,
                root_lockfile.as_deref(),
                &target_dir,
                sdk.toolchain_channel.as_deref(),
                wasm_target,
                config.profile,
                NativeOutputKind::Executable,
                config.reporter,
            );
            let baml_res = baml_handle
                .join()
                .unwrap_or_else(|_| Err(anyhow!("BAML wasm compilation thread panicked")));
            (baml_res, cargo_res)
        });
        (wasm_obj_res?, runtime_lib, extras_res?)
    };

    let std_libs = native_link::resolve_wasm_std_libs(
        wasm_obj.needed_rust_crates.iter().map(String::as_str),
        config.std_lib_dir,
        &runtime_lib,
    )?;

    config
        .reporter
        .spin("Linking", format!("wasm ({wasm_target})"));
    native_link::link_wasm_artifact(
        &wasm_obj,
        &runtime_lib,
        &std_libs,
        &extras,
        output_wasm,
        config.profile == NativeBuildProfile::Release,
        run_wasm_opt,
        host_image.is_some(),
        &wasm_obj.rust_fn_symbols,
    )?;

    let size_bytes = fs::metadata(output_wasm).map(|m| m.len()).unwrap_or(0);
    Ok(NativeBuildOutcome::Built {
        output_path: output_wasm.to_path_buf(),
        size_bytes,
    })
}

/// Serializes the host package metadata, type/global runtime IDs, and ordinary
/// package sources needed by the sidecar `compiler.wasm` for
/// `reflect.Package.compile`.
fn build_wasm_host_image(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
) -> Vec<u8> {
    let mut raw_roots = Vec::new();
    for &pkg in world_roots(db, root) {
        if pkg != root && pkg.files(db).is_empty() {
            continue;
        }
        raw_roots.push(pkg);
    }
    let ordered_roots = program_order(db, root, &raw_roots);

    let qualified_name = |ns: &[baml_db::Name], name: &baml_db::Name| -> String {
        if ns.is_empty() {
            name.as_str().to_owned()
        } else {
            let mut out = String::new();
            for seg in ns {
                out.push_str(seg.as_str());
                out.push('.');
            }
            out.push_str(name.as_str());
            out
        }
    };

    let mut host_package_ids = serde_json::Map::new();
    let mut packages = Vec::with_capacity(linked.packages.len());

    for (idx, p) in linked.packages.iter().enumerate() {
        let is_lang = matches!(p.kind, PackageKind::Language(_));
        let name = p
            .meta
            .claimed
            .name
            .as_deref()
            .unwrap_or(p.display_name.as_str())
            .to_owned();
        if let Some(claimed) = p.meta.claimed.name.as_deref() {
            host_package_ids.insert(claimed.to_owned(), serde_json::Value::from(p.idx.raw()));
        }

        let mut type_defs = serde_json::Map::new();
        for td_idx in p.type_def_range.clone() {
            let (_, def) = &linked.type_defs[td_idx as usize];
            type_defs.insert(
                qualified_name(&def.namespace, &def.name),
                serde_json::Value::from(td_idx),
            );
        }

        let mut globals = serde_json::Map::new();
        for g_idx in p.global_range.clone() {
            let (_, g) = &linked.globals[g_idx as usize];
            globals.insert(
                qualified_name(&g.namespace, &g.name),
                serde_json::Value::from(g_idx),
            );
        }

        let edges: Vec<serde_json::Value> = if is_lang {
            Vec::new()
        } else {
            p.edges
                .iter()
                .map(|e| serde_json::json!([e.name.as_str(), e.target.raw()]))
                .collect()
        };

        let files: Vec<serde_json::Value> = if is_lang {
            Vec::new()
        } else if let Some(&pkg_root) = ordered_roots.get(idx) {
            let base = pkg_root.path(db);
            pkg_root
                .files(db)
                .iter()
                .map(|f| {
                    let abs = f.path(db);
                    let rel = abs
                        .strip_prefix(base)
                        .unwrap_or(abs.as_path())
                        .to_string_lossy()
                        .replace('\\', "/");
                    serde_json::json!([rel, f.text(db)])
                })
                .collect()
        } else {
            Vec::new()
        };

        let exclude_tests = ordered_roots
            .get(idx)
            .is_some_and(|pkg_root| pkg_root.exclude_tests(db));

        packages.push(serde_json::json!({
            "id": p.idx.raw(),
            "name": name,
            "is_lang": is_lang,
            "exclude_tests": exclude_tests,
            "files": files,
            "edges": edges,
            "type_defs": type_defs,
            "globals": globals,
        }));
    }

    serde_json::to_vec(&serde_json::json!({
        "host_package_ids": host_package_ids,
        "packages": packages,
    }))
    .expect("host image serializes")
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

fn scaffold_lib_rs_crate_name(rel: &Path) -> Option<&str> {
    let mut comps = rel.components();
    if comps.next()?.as_os_str() != "crates" {
        return None;
    }
    let crate_comp = comps.next()?.as_os_str().to_str()?;
    let src_comp = comps.next()?.as_os_str();
    let file_comp = comps.next()?.as_os_str();
    if comps.next().is_none() && src_comp == "src" && file_comp == "lib.rs" {
        Some(crate_comp)
    } else {
        None
    }
}

#[cfg(test)]
fn is_scaffold_lib_rs(rel: &Path) -> bool {
    scaffold_lib_rs_crate_name(rel).is_some()
}

fn scaffolded_crate_names(scaffolded: &[PathBuf]) -> Vec<String> {
    scaffolded
        .iter()
        .filter_map(|rel| scaffold_lib_rs_crate_name(rel).map(str::to_string))
        .collect()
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

        let workspace_pkg_name = pkg_root
            .claim(db)
            .name
            .clone()
            .or_else(|| pkg_root.self_name(db).map(|n| n.as_str().to_string()))
            .or_else(|| {
                pkg_root
                    .path(db)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| canonical_name.clone());

        let bcu = lower_package_local(db, pkg_root, baml_db::baml_compiler2_emit::OptLevel::Zero)
            .as_ref()
            .map_err(|err| anyhow!("failed to lower package `{canonical_name}` to BCU: {err}"))?
            .clone();
        let dep_metas = collect_dep_metas(db, pkg_root, &bcu)?;
        let native_dir = pkg_root.path(db).join("baml_native");

        out.push(OrdinaryPackageInfo {
            root: pkg_root,
            canonical_name,
            workspace_pkg_name,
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
/// 2. `<toolchain_root>/rust/` across `$BAML_TOOLCHAIN_DIR`, `<exe_dir>/..`,
///    and `$BAML_HOME/toolchains/{<VER>,dev}`
/// 3. Local BAML repo checkout (`baml_language/`)
pub(crate) fn resolve_rust_sdk() -> Result<ResolvedRustSdk> {
    let env_dir = native_link::non_empty_os_var(RUST_SDK_DIR_ENV).map(PathBuf::from);
    let env = ToolchainEnv::from_process();
    let manifest_dir = option_env!("CARGO_MANIFEST_DIR").map(Path::new);
    resolve_rust_sdk_in(&env, env_dir.as_deref(), manifest_dir)
}

fn resolve_rust_sdk_in(
    env: &ToolchainEnv,
    env_dir: Option<&Path>,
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

    for (label, root) in env.toolchain_roots() {
        let rust_dir = root.join("rust");
        if let Some(sdk) = inspect_sdk_dir(&rust_dir) {
            return Ok(sdk);
        }
        searched.push(format!("{label} rust SDK (`{}`)", rust_dir.display()));
    }

    // Local BAML repo checkout fallback: walk ancestors of `exe_dir`, then
    // compile-time `CARGO_MANIFEST_DIR`.
    for start in env.exe_dir.as_deref().into_iter().chain(manifest_dir) {
        for ancestor in start.ancestors() {
            if let Some(sdk) = inspect_repo_checkout(ancestor) {
                return Ok(sdk);
            }
        }
    }

    let searched_list = native_link::format_searched(&searched);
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
        // One absolute path shared by every package. Per-package
        // `generated/.sdk` symlinks would give Cargo a different path to the
        // same SDK crates for each package an umbrella build links, which it
        // rejects as a lockfile collision. `generated/` is rebuilt on every
        // sync and `Cargo.lock` records no paths, so nothing machine-specific
        // is committed.
        return Some(ResolvedRustSdk {
            runtime_dep: RuntimeDepSpec::Path(canonical.join("baml_native_rt")),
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
        entries.push((pkg_name.as_str(), manifest_path.parent(), text));
    }
    merge_manifest_patches(&entries)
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

fn merge_manifest_patches(entries: &[(&str, Option<&Path>, String)]) -> Result<Option<String>> {
    if entries.is_empty() {
        return Ok(None);
    }

    // Map: source_name -> dep_name -> (owning_pkg_name, toml::Value)
    let mut merged: BTreeMap<String, BTreeMap<String, (String, toml::Value)>> = BTreeMap::new();

    for (pkg_name, manifest_dir, manifest_toml) in entries {
        let mut doc: toml::Table = toml::from_str(manifest_toml)
            .with_context(|| format!("failed to parse `Cargo.toml` in package `{pkg_name}`"))?;
        let Some(patch_val) = doc.remove("patch") else {
            continue;
        };
        let toml::Value::Table(patch_root) = patch_val else {
            anyhow::bail!("invalid `[patch]` in package `{pkg_name}`: expected a TOML table");
        };
        for (source, source_val) in patch_root {
            let toml::Value::Table(deps) = source_val else {
                anyhow::bail!(
                    "invalid `[patch.{source}]` in package `{pkg_name}`: expected a TOML table"
                );
            };
            let source_entry = merged.entry(source.clone()).or_default();
            for (dep_name, mut dep_val) in deps {
                resolve_patch_dep_path(&mut dep_val, *manifest_dir);
                if let Some((prev_pkg, prev_val)) = source_entry.get(&dep_name) {
                    if *prev_val != dep_val {
                        anyhow::bail!(
                            "conflicting `[patch.{source}].{dep_name}` between packages \
                             `{prev_pkg}` and `{pkg_name}`"
                        );
                    }
                } else {
                    source_entry.insert(dep_name, ((*pkg_name).to_string(), dep_val));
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

fn resolve_explicit_rustc_path(raw: PathBuf) -> Result<PathBuf> {
    if raw.is_relative() && raw.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
        std::path::absolute(&raw).with_context(|| {
            format!(
                "failed to resolve relative `{BAML_RUSTC_ENV}` path `{}`",
                raw.display()
            )
        })
    } else {
        Ok(raw)
    }
}

fn render_rust_toolchain_toml(channel: &str, cross_target: Option<&str>) -> String {
    match cross_target {
        Some(triple) => format!("[toolchain]\nchannel = \"{channel}\"\ntargets = [\"{triple}\"]\n"),
        None => format!("[toolchain]\nchannel = \"{channel}\"\n"),
    }
}

/// Configure pinned `rustc` for the umbrella build:
/// - If `rustup` is on `PATH` (and `BAML_RUSTC` is unset), write
///   `rust-toolchain.toml` into `umbrella_dir` using `sdk_channel` or `"1.91.1"`,
///   plus `targets = ["<cross_target>"]` when cross-compiling so rustup installs
///   the target `rust-std` automatically on first use.
/// - Otherwise, validate `BAML_RUSTC` or `PATH` `rustc --version >= 1.91.1`
///   and return the resolved `rustc` path.
fn configure_rust_toolchain(
    umbrella_dir: &Path,
    sdk_channel: Option<&str>,
    cross_target: Option<&str>,
) -> Result<Option<PathBuf>> {
    let explicit_rustc = native_link::non_empty_os_var(BAML_RUSTC_ENV)
        .map(PathBuf::from)
        .map(resolve_explicit_rustc_path)
        .transpose()?;
    if explicit_rustc.is_none() && native_link::find_executable_in_path("rustup").is_some() {
        let channel = sdk_channel.unwrap_or(DEFAULT_TOOLCHAIN_CHANNEL);
        let toolchain_toml = render_rust_toolchain_toml(channel, cross_target);
        write_file_atomic(
            &umbrella_dir.join("rust-toolchain.toml"),
            toolchain_toml.as_bytes(),
        )
        .context("failed to write umbrella rust-toolchain.toml")?;
        return Ok(None);
    }

    let rustc_bin = match explicit_rustc {
        Some(path) => path,
        None => native_link::find_executable_in_path("rustc").ok_or_else(|| {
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
    let filename = native_link::std_lib_filename(UMBRELLA_CRATE_NAME, target_triple);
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

fn write_file_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let nonce = uuid::Uuid::new_v4().simple();
    let tmp_path = parent.join(format!(".{file_name}.{}.{nonce}.tmp", std::process::id()));
    if let Err(err) = fs::write(&tmp_path, contents) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn umbrella_staging_dir(
    cargo_target_dir: &Path,
    deps: &[UmbrellaDep],
    seed_lockfile_bytes: Option<&[u8]>,
) -> PathBuf {
    let mut hasher = Sha256::new();
    for dep in deps {
        hasher.update(dep.package_name.as_bytes());
        hasher.update([0]);
        hasher.update(dep.path.as_os_str().as_encoded_bytes());
        hasher.update(b"\n");
    }
    if let Some(lock_bytes) = seed_lockfile_bytes {
        hasher.update(b"\0lockfile\0");
        hasher.update(lock_bytes);
    }
    let digest = hasher.finalize();
    cargo_target_dir
        .join("baml_umbrella")
        .join(hex::encode(&digest[..8]))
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
    reporter: &Reporter,
) -> Result<ExtraLinkInputs> {
    let seed_lock_bytes = seed_lockfile
        .filter(|p| p.is_file())
        .and_then(|p| fs::read(p).ok());
    let umbrella_dir = umbrella_staging_dir(cargo_target_dir, deps, seed_lock_bytes.as_deref());
    fs::create_dir_all(&umbrella_dir).with_context(|| {
        format!(
            "failed to create umbrella staging directory {}",
            umbrella_dir.display()
        )
    })?;

    // Note: `bex2_runtime`'s `entry` feature is a no-op (C `main` is emitted
    // only by `baml_cranelift` when `pack_mode.is_some()`), so the synthetic
    // umbrella `staticlib` never carries an entrypoint for `SharedLibrary`.
    let spec = UmbrellaCrateSpec {
        crate_name: UMBRELLA_CRATE_NAME.to_string(),
        deps: deps.to_vec(),
        patch_sections,
    };
    generate_umbrella_crate(&umbrella_dir, &spec)
        .context("failed to generate umbrella staticlib crate")?;

    let host_triple = native_link::host_target_triple();
    let cross_target = (target_triple != host_triple).then_some(target_triple);
    let explicit_rustc = configure_rust_toolchain(&umbrella_dir, sdk_channel, cross_target)?;

    let umbrella_lock = umbrella_dir.join("Cargo.lock");
    if !umbrella_lock.exists()
        && let Some(lock_bytes) = seed_lock_bytes.as_deref()
    {
        let _ = write_file_atomic(&umbrella_lock, lock_bytes);
    }

    let started = Instant::now();

    // Try `--offline` first so cached/air-gapped builds never hit the network;
    // fall back to online only if Cargo failed due to offline resolution.
    let mut run = None;
    for offline in [true, false] {
        if !offline {
            reporter.spin("Fetching", "Rust crate dependencies (online)");
        }
        let attempt = run_cargo_umbrella(
            &umbrella_dir,
            cargo_target_dir,
            explicit_rustc.as_deref(),
            cross_target,
            target_triple,
            profile,
            output_kind,
            offline,
        )?;
        let retry_online =
            offline && !attempt.status.success() && should_retry_online(&attempt.stderr);
        run = Some(attempt);
        if !retry_online {
            break;
        }
    }
    let run = run.expect("at least one cargo invocation");

    if !run.status.success() {
        let stderr = String::from_utf8_lossy(&run.stderr);
        if !stderr.trim().is_empty() {
            eprintln!("{}", stderr.trim_end());
        }
        let hint = cross_target
            .and_then(|triple| cross_c_compiler_hint(triple, &stderr))
            .map(|msg| format!("\n{msg}"))
            .unwrap_or_default();
        anyhow::bail!(
            "failed to compile native Rust extension(s) (cargo exited with {}){hint}",
            run.status
                .code()
                .map_or_else(|| "signal".to_string(), |c| c.to_string())
        );
    }

    let elapsed = started.elapsed();
    if run.built_crates > 0 {
        reporter.spin(
            "Compiled",
            format!(
                "{} Rust crate{} in {:.1}s",
                run.built_crates,
                if run.built_crates == 1 { "" } else { "s" },
                elapsed.as_secs_f64()
            ),
        );
    }

    let fallback_archive =
        expected_umbrella_archive_path(cargo_target_dir, cross_target, target_triple, profile);
    let mut extras = run.link_acc.finish(&run.stderr, Some(&fallback_archive))?;

    // When Cargo hits cache for the deterministic umbrella crate, `rustc` is not
    // re-invoked so `--print=native-static-libs` isn't emitted again. Persist
    // and reuse link metadata alongside the staging dir so cached runs keep
    // exact `-L` / `-l` flags.
    let meta_path = umbrella_dir.join(format!(
        "link_meta_{target_triple}_{}.json",
        match profile {
            NativeBuildProfile::Dev => "dev",
            NativeBuildProfile::Release => "release",
        }
    ));
    if !extras.native_static_libs.is_empty() {
        if let Ok(json) = serde_json::to_string(&extras) {
            let _ = write_file_atomic(&meta_path, json.as_bytes());
        }
    } else if let Ok(raw) = fs::read_to_string(&meta_path)
        && let Ok(cached) = serde_json::from_str::<ExtraLinkInputs>(&raw)
    {
        if extras.lib_dirs.is_empty() {
            extras.lib_dirs = cached.lib_dirs;
        }
        if extras.framework_dirs.is_empty() {
            extras.framework_dirs = cached.framework_dirs;
        }
        extras.native_static_libs = cached.native_static_libs;
    }

    Ok(extras)
}

#[derive(serde::Deserialize)]
#[serde(tag = "reason")]
enum CargoMessage {
    #[serde(rename = "compiler-artifact")]
    CompilerArtifact {
        #[serde(default)]
        fresh: bool,
        #[serde(default)]
        target: CargoTarget,
        #[serde(default)]
        filenames: Vec<String>,
    },
    #[serde(rename = "build-script-executed")]
    BuildScriptExecuted {
        #[serde(default)]
        linked_paths: Vec<String>,
    },
    #[serde(rename = "compiler-message")]
    CompilerMessage {
        #[serde(default)]
        message: CargoDiagnostic,
    },
    #[serde(other)]
    Other,
}

#[derive(Default, serde::Deserialize)]
struct CargoTarget {
    #[serde(default)]
    name: String,
    #[serde(default)]
    crate_types: Vec<String>,
}

#[derive(Default, serde::Deserialize)]
struct CargoDiagnostic {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    rendered: Option<String>,
}

/// Single-pass Cargo JSON accumulator fed directly from the stdout reader
/// thread, collecting [`ExtraLinkInputs`] while reporting compiled crate names
/// to the live TTY spinner.
#[derive(Default)]
struct CargoLinkAccumulator {
    archive_path: Option<PathBuf>,
    lib_dirs: Vec<PathBuf>,
    framework_dirs: Vec<PathBuf>,
    native_static_libs: Vec<String>,
    seen_lib_dirs: HashSet<PathBuf>,
    seen_framework_dirs: HashSet<PathBuf>,
}

impl CargoLinkAccumulator {
    fn feed_json_line(&mut self, line: &str) -> Option<(String, bool)> {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            return None;
        }
        let msg: CargoMessage = serde_json::from_str(trimmed).ok()?;
        match msg {
            CargoMessage::CompilerArtifact {
                fresh,
                target,
                filenames,
            } => {
                if target.name == UMBRELLA_CRATE_NAME
                    && target.crate_types.iter().any(|ct| ct == "staticlib")
                {
                    for f in filenames {
                        if f.ends_with(".a") || f.ends_with(".lib") {
                            self.archive_path = Some(PathBuf::from(f));
                        }
                    }
                }
                Some((target.name, fresh))
            }
            CargoMessage::BuildScriptExecuted { linked_paths } => {
                for raw in linked_paths {
                    if let Some(fw) = raw.strip_prefix("framework=") {
                        let dir = PathBuf::from(fw);
                        if self.seen_framework_dirs.insert(dir.clone()) {
                            self.framework_dirs.push(dir);
                        }
                    } else if raw.starts_with("crate=") || raw.starts_with("dependency=") {
                        // Rust rlib search directories — not native C library paths.
                    } else {
                        let native = raw
                            .strip_prefix("native=")
                            .or_else(|| raw.strip_prefix("all="))
                            .unwrap_or(&raw);
                        let dir = PathBuf::from(native);
                        if self.seen_lib_dirs.insert(dir.clone()) {
                            self.lib_dirs.push(dir);
                        }
                    }
                }
                None
            }
            CargoMessage::CompilerMessage { message } => {
                let text = message.message.as_deref().or(message.rendered.as_deref());
                if let Some(text) = text
                    && let Some((_, rest)) = text.split_once("native-static-libs:")
                {
                    self.native_static_libs
                        .extend(native_link::parse_native_static_libs(rest));
                }
                None
            }
            CargoMessage::Other => None,
        }
    }

    fn finish(
        mut self,
        stderr_bytes: &[u8],
        fallback_archive: Option<&Path>,
    ) -> Result<ExtraLinkInputs> {
        // Fallback: capture `native-static-libs:` from stderr if Cargo emitted
        // it there instead of as a JSON compiler-message.
        if self.native_static_libs.is_empty() {
            let stderr = String::from_utf8_lossy(stderr_bytes);
            for line in stderr.lines() {
                if let Some((_, rest)) = line.split_once("native-static-libs:") {
                    self.native_static_libs
                        .extend(native_link::parse_native_static_libs(rest));
                }
            }
        }

        let archive = self
            .archive_path
            .or_else(|| {
                fallback_archive
                    .filter(|p| p.is_file())
                    .map(Path::to_path_buf)
            })
            .ok_or_else(|| {
                anyhow!(
                    "cargo succeeded but did not report a staticlib artifact for `{UMBRELLA_CRATE_NAME}`"
                )
            })?;

        Ok(ExtraLinkInputs {
            archives: vec![archive],
            lib_dirs: self.lib_dirs,
            framework_dirs: self.framework_dirs,
            native_static_libs: self.native_static_libs,
        })
    }
}

struct CargoRunResult {
    status: ExitStatus,
    stderr: Vec<u8>,
    built_crates: usize,
    link_acc: CargoLinkAccumulator,
}

#[derive(Default)]
struct CargoProgressState {
    in_flight: VecDeque<String>,
    built_crates: usize,
    phase: Option<String>,
}

impl CargoProgressState {
    fn format_message(&self) -> String {
        if !self.in_flight.is_empty() {
            let shown: Vec<&str> = self.in_flight.iter().take(3).map(String::as_str).collect();
            let extra = self.in_flight.len().saturating_sub(shown.len());
            let suffix = if extra > 0 {
                format!(" (+{extra} more)")
            } else {
                String::new()
            };
            format!(
                "cargo [{} built] {}{suffix}",
                self.built_crates,
                shown.join(", ")
            )
        } else if let Some(phase) = &self.phase {
            format!("cargo {phase}")
        } else {
            format!("cargo [{} built]", self.built_crates)
        }
    }
}

fn parse_cargo_stderr_crate(line: &str) -> Option<(&'static str, String)> {
    let trimmed = line.trim_start();
    for verb in ["Compiling ", "Checking "] {
        if let Some(rest) = trimmed.strip_prefix(verb) {
            let mut parts = rest.split_whitespace();
            let name = parts.next()?;
            let ver = parts.next();
            let label = match ver {
                Some(v) if v.starts_with('v') => format!("{name} {v}"),
                _ => name.to_string(),
            };
            return Some(("compiling", label));
        }
    }
    for verb in ["Updating ", "Locking ", "Downloading ", "Downloaded "] {
        if trimmed.starts_with(verb) {
            return Some(("phase", trimmed.to_string()));
        }
    }
    None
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
) -> Result<CargoRunResult> {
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
        if native_link::non_empty_os_var(&linker_env).is_none()
            && native_link::is_linux(triple)
            && let Ok(lld) = native_link::resolve_baml_lld()
        {
            cmd.env(linker_env, lld);
        }
    }
    // For Linux shared libraries, ensure the umbrella `staticlib` compiles
    // position-independent code via target-scoped `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`
    // (never global `RUSTFLAGS`).
    if output_kind == NativeOutputKind::SharedLibrary && native_link::is_linux(target_triple) {
        let prefix = cargo_target_env_prefix(target_triple);
        let rustflags_env = format!("{prefix}_RUSTFLAGS");
        let existing =
            native_link::non_empty_os_var(&rustflags_env).and_then(|v| v.into_string().ok());
        cmd.env(rustflags_env, ensure_pic_in_rustflags(existing.as_deref()));
    }
    if offline {
        cmd.arg("--offline");
    }
    cmd.args(["--", "--print=native-static-libs"])
        .current_dir(umbrella_dir)
        .env("CARGO_TARGET_DIR", cargo_target_dir)
        // Clear any inherited rustc wrapper (e.g. repo-local `baml-sccache` /
        // `mise` shims from `.envrc`) because `umbrella_dir` lives outside the
        // repo root where repo-scoped shims fail to resolve.
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER")
        // Avoid ambient LTO overrides (e.g. `CARGO_PROFILE_RELEASE_LTO=thin`)
        // changing how `std` CGUs are emitted in the umbrella `staticlib`,
        // which causes duplicate `std` symbols against `libbex2_runtime.a`.
        .env_remove("CARGO_PROFILE_RELEASE_LTO")
        .env_remove("CARGO_PROFILE_DEV_LTO")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(rustc) = explicit_rustc {
        cmd.env("RUSTC", rustc);
    }

    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            anyhow!(
                "`cargo` was not found on PATH. Building BAML projects with native `rust` \
                 declarations requires Rust: install it from https://rustup.rs (Homebrew's \
                 `rustup` keeps `cargo` in `$(brew --prefix rustup)/bin`; add that to PATH)."
            )
        } else {
            anyhow::Error::new(err).context("failed to invoke `cargo rustc`")
        }
    })?;
    let stdout = child.stdout.take().expect("piped cargo stdout");
    let stderr = child.stderr.take().expect("piped cargo stderr");

    let show_live_spinner =
        crate::output::progress() && !crate::reporter::quiet() && console::Term::stderr().is_term();
    let pb = if show_live_spinner {
        let spinner = indicatif::ProgressBar::new_spinner();
        spinner.set_style(
            indicatif::ProgressStyle::with_template("    {spinner:.magenta} {msg}")
                .unwrap_or_else(|_| indicatif::ProgressStyle::default_spinner()),
        );
        spinner.enable_steady_tick(Duration::from_millis(80));
        spinner.set_message("cargo resolving workspace...");
        Some(spinner)
    } else {
        None
    };

    let state = Arc::new(Mutex::new(CargoProgressState::default()));

    let state_out = Arc::clone(&state);
    let pb_out = pb.clone();
    let stdout_thread = std::thread::spawn(move || {
        let mut acc = CargoLinkAccumulator::default();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if let Some((crate_name, fresh)) = acc.feed_json_line(&line)
                && let Ok(mut guard) = state_out.lock()
            {
                if !fresh && crate_name != UMBRELLA_CRATE_NAME {
                    guard.built_crates += 1;
                }
                if !crate_name.is_empty() {
                    let normalized = crate_name.replace('-', "_");
                    if let Some(pos) = guard.in_flight.iter().position(|entry| {
                        entry
                            .split_whitespace()
                            .next()
                            .is_some_and(|n| n.replace('-', "_") == normalized)
                    }) {
                        guard.in_flight.remove(pos);
                    }
                }
                if let Some(spinner) = &pb_out {
                    spinner.set_message(guard.format_message());
                }
            }
            line.clear();
        }
        acc
    });

    let state_err = Arc::clone(&state);
    let pb_err = pb.clone();
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if let Some((kind, label)) = parse_cargo_stderr_crate(&line)
                && let Ok(mut guard) = state_err.lock()
            {
                if kind == "compiling" {
                    if !guard.in_flight.contains(&label) {
                        guard.in_flight.push_back(label);
                    }
                } else {
                    guard.phase = Some(label);
                }
                if let Some(spinner) = &pb_err {
                    spinner.set_message(guard.format_message());
                }
            }
            buf.extend_from_slice(line.as_bytes());
            line.clear();
        }
        buf
    });

    let status = child.wait().context("failed waiting for `cargo rustc`")?;
    let link_acc = stdout_thread.join().unwrap_or_default();
    let stderr_bytes = stderr_thread.join().unwrap_or_default();
    if let Some(spinner) = pb {
        spinner.finish_and_clear();
    }
    let built_crates = state.lock().map(|g| g.built_crates).unwrap_or(0);

    Ok(CargoRunResult {
        status,
        stderr: stderr_bytes,
        built_crates,
        link_acc,
    })
}

fn cross_c_compiler_hint(target_triple: &str, stderr: &str) -> Option<String> {
    let missing_c_tool = stderr.contains("failed to find tool")
        || stderr.contains("ToolNotFound")
        || (stderr.contains("cc::Build") && stderr.contains("not found"));
    if !missing_c_tool {
        return None;
    }
    let cc_var = format!("CC_{}", target_triple.replace('-', "_"));
    let zig_target = target_triple.replace("-unknown-", "-");
    Some(format!(
        "hint: a Rust dependency compiles C/C++ code for `{target_triple}` via `cc`, \
         which requires a cross C compiler. Install the target cross-compiler (e.g. \
         `{target_triple}-gcc`) or set `{cc_var}=\"zig cc -target {zig_target}\"` \
         (target-scoped so host build scripts and proc-macros keep using the host compiler)."
    ))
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
    fn render_rust_toolchain_toml_includes_cross_target_only_when_cross_compiling() {
        assert_eq!(
            render_rust_toolchain_toml("1.98.0", None),
            "[toolchain]\nchannel = \"1.98.0\"\n"
        );
        assert_eq!(
            render_rust_toolchain_toml("1.98.0", Some("aarch64-unknown-linux-gnu")),
            "[toolchain]\nchannel = \"1.98.0\"\ntargets = [\"aarch64-unknown-linux-gnu\"]\n"
        );
    }

    #[test]
    fn cross_c_compiler_hint_triggers_only_for_missing_cc_tool() {
        let hint = cross_c_compiler_hint(
            "aarch64-unknown-linux-gnu",
            "error occurred in cc-rs: failed to find tool \"aarch64-linux-gnu-gcc\": No such file",
        )
        .expect("should produce hint");
        assert!(hint.contains("CC_aarch64_unknown_linux_gnu"), "{hint}");
        assert!(hint.contains("zig cc -target aarch64-linux-gnu"), "{hint}");
        assert_eq!(
            cross_c_compiler_hint(
                "aarch64-unknown-linux-gnu",
                "error[E0308]: mismatched types"
            ),
            None
        );
    }

    #[test]
    fn merge_manifest_patches_merges_disjoint_and_rejects_conflicts() {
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
        let merged = merge_manifest_patches(&[a.clone(), b]).unwrap().unwrap();
        assert!(merged.contains("foo"), "{merged}");
        assert!(merged.contains("bar"), "{merged}");

        // Identical patches across packages merge cleanly.
        let same = merge_manifest_patches(&[a.clone(), ("pkg_c", None, a.2.clone())])
            .unwrap()
            .unwrap();
        assert!(same.contains("foo"), "{same}");

        // Conflicting patches for the same crate error clearly.
        let conflict = (
            "pkg_d",
            None,
            "[patch.crates-io]\nfoo = { path = \"/tmp/other_foo\" }\n".to_string(),
        );
        let err = merge_manifest_patches(&[a, conflict]).unwrap_err();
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
    fn cargo_link_accumulator_extracts_artifact_paths_and_libs() {
        let json_stdout = concat!(
            r#"{"reason":"build-script-executed","linked_paths":["native=/opt/custom/lib","framework=/Library/Frameworks","dependency=/tmp/deps"]}"#,
            "\n",
            r#"{"reason":"compiler-message","message":{"level":"note","message":"native-static-libs: -framework Security -liconv \"C:\\Program Files\\foo.lib\""}}"#,
            "\n",
            r#"{"reason":"compiler-artifact","target":{"name":"baml_native_umbrella","crate_types":["staticlib"]},"filenames":["/tmp/target/release/libbaml_native_umbrella.a"]}"#,
            "\n",
            r#"{"reason":"build-finished","success":true}"#,
            "\n",
        );

        let mut acc = CargoLinkAccumulator::default();
        let mut artifacts = Vec::new();
        for line in json_stdout.lines() {
            if let Some(item) = acc.feed_json_line(line) {
                artifacts.push(item);
            }
        }
        assert_eq!(artifacts, vec![(UMBRELLA_CRATE_NAME.to_string(), false)]);

        let extras = acc.finish(b"", None).unwrap();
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
    fn resolve_rust_sdk_uses_one_absolute_path_for_standalone_and_repo() {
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

        let empty_env = ToolchainEnv::default();
        let sdk = resolve_rust_sdk_in(&empty_env, Some(&standalone), None).unwrap();
        assert_eq!(
            sdk.runtime_dep,
            RuntimeDepSpec::Path(
                fs::canonicalize(&standalone)
                    .unwrap()
                    .join("baml_native_rt")
            )
        );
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

        let sdk = resolve_rust_sdk_in(&empty_env, Some(&repo), None).unwrap();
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

        let tc_env = ToolchainEnv {
            toolchain_dir: Some(tc),
            ..Default::default()
        };
        let sdk = resolve_rust_sdk_in(&tc_env, None, None).unwrap();
        assert!(matches!(sdk.runtime_dep, RuntimeDepSpec::Path(_)));

        let home = tmp.path().join("home");
        fs::create_dir_all(home.join("toolchains/dev/rust/baml_native_rt")).unwrap();
        fs::write(
            home.join("toolchains/dev/rust/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();
        let home_env = ToolchainEnv {
            baml_home: Some(home),
            ..Default::default()
        };
        let sdk = resolve_rust_sdk_in(&home_env, None, None).unwrap();
        assert!(matches!(sdk.runtime_dep, RuntimeDepSpec::Path(_)));
    }

    #[test]
    fn resolve_explicit_rustc_path_absolutizes_relative_paths_with_separators() {
        assert_eq!(
            resolve_explicit_rustc_path(PathBuf::from("rustc")).unwrap(),
            PathBuf::from("rustc")
        );

        let resolved = resolve_explicit_rustc_path(PathBuf::from("./tools/rustc")).unwrap();
        assert!(
            resolved.is_absolute(),
            "expected absolute path: {resolved:?}"
        );
        assert!(resolved.ends_with(Path::new("tools/rustc")), "{resolved:?}");
    }

    #[test]
    fn umbrella_staging_dir_hashes_seed_lockfile_contents() {
        let target_dir = Path::new("/tmp/baml_native/target");
        let deps = vec![UmbrellaDep {
            package_name: "baml_glue_demo_default".to_string(),
            path: PathBuf::from("/tmp/demo/baml_native/generated/glue_default"),
        }];
        let no_lock = umbrella_staging_dir(target_dir, &deps, None);
        let lock_v1 = umbrella_staging_dir(target_dir, &deps, Some(b"version = 4\n# v1\n"));
        let lock_v2 = umbrella_staging_dir(target_dir, &deps, Some(b"version = 4\n# v2\n"));
        let lock_v1_again = umbrella_staging_dir(target_dir, &deps, Some(b"version = 4\n# v1\n"));

        assert_ne!(no_lock, lock_v1);
        assert_ne!(lock_v1, lock_v2);
        assert_eq!(lock_v1, lock_v1_again);
    }

    #[test]
    fn write_file_atomic_replaces_existing_without_leaving_temp_files() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("link_meta.json");
        write_file_atomic(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");

        write_file_atomic(&target, b"second").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");

        let entries: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("link_meta.json")]);
    }
}
