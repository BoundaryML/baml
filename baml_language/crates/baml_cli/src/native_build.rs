//! Compiles a BAML program to machine code, for every `--native` command.
//!
//! `LinkedMirProgram` goes through `baml_cranelift::compile`, and is linked with
//! the prebuilt runtime and standard library. If the program can reach a Rust
//! function of a package, [`rust`] compiles that package's Rust at the same
//! time. Otherwise no Rust tool runs.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use baml_cranelift::{CompileOptions, CompileRoots, PackMode, RuntimeProfile, TargetTriple};
use baml_db::{
    ProjectDatabase, SourceRoot,
    baml_compiler2_hir::package::{program_order, world_roots},
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};

use crate::{
    native_link::{self, ExtraLinkInputs, NativeOutputKind},
    reporter::Reporter,
    rust::{self, RustOptions, RustPackage},
};

/// How much to optimize the user's Rust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeBuildProfile {
    /// For `baml run` and `baml test`, where a fast build matters more.
    Dev,
    /// For `baml build`.
    Release,
}

/// How to build a program.
pub(crate) struct NativeBuildConfig<'a> {
    pub target_triple: &'a str,
    pub profile: NativeBuildProfile,
    pub runtime_lib: Option<&'a Path>,
    pub std_lib_dir: Option<&'a Path>,
    pub rust: RustOptions,
    pub reporter: &'a Reporter,
}

/// Checks that every item of the root package can be compiled to machine
/// code. Does not touch the disk.
pub(crate) fn check_native_readonly(linked: &LinkedMirProgram) -> Result<()> {
    let roots = CompileRoots::root_package(linked);
    let options = CompileOptions {
        opt_level: crate::project_session::CLI_OPT_LEVEL,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let target = TargetTriple(native_link::host_target_triple());
    baml_cranelift::compile(linked, &roots, None, &target, &options)
        .map_err(|error| anyhow!("native compilation check failed: {error}"))?;
    Ok(())
}

/// Compiles `linked` to an executable or a shared library at `output_path`, and
/// returns its size in bytes.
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
) -> Result<u64> {
    let options = CompileOptions {
        opt_level: crate::project_session::CLI_OPT_LEVEL,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let target = TargetTriple(config.target_triple.to_string());
    let compile = || {
        baml_cranelift::compile(linked, roots, pack_mode, &target, &options)
            .map_err(|error| anyhow!("compilation failed: {error}"))
    };

    let runtime_lib = native_link::resolve_runtime_lib(config.runtime_lib, config.target_triple)?;
    let home = rust::home_of(db, root);
    let ReachableRust { packages, all } = reachable_rust(db, root, &home, linked, roots)?;
    let (object, extras) = if packages.is_empty() {
        config
            .reporter
            .spin("Compiling", format!("BAML ({})", config.target_triple));
        (compile()?, ExtraLinkInputs::default())
    } else {
        let names: Vec<&str> = packages
            .iter()
            .map(|package| package.name.as_str())
            .collect();
        config.reporter.spin(
            "Compiling",
            format!("BAML and the Rust of {}", names.join(", ")),
        );
        let (object, extras) = std::thread::scope(|scope| {
            let baml = scope.spawn(compile);
            let rust = rust::build(&packages, &all, &home, output_kind, config);
            let baml = baml
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            (baml, rust)
        });
        (object?, extras?)
    };

    let std_libs = native_link::resolve_std_libs(
        object.needed_rust_crates.iter().map(String::as_str),
        config.std_lib_dir,
        &runtime_lib,
        config.target_triple,
    )?;
    let artifact = match output_kind {
        NativeOutputKind::Executable => "binary",
        NativeOutputKind::SharedLibrary => "shared library",
    };
    config
        .reporter
        .spin("Linking", format!("{artifact} ({})", config.target_triple));
    native_link::link_native_artifact(
        &object,
        &runtime_lib,
        &std_libs,
        &extras,
        output_path,
        config.target_triple,
        output_kind,
        config.profile == NativeBuildProfile::Release,
        native_link::LinkSymbols::Strip,
    )?;
    Ok(std::fs::metadata(output_path).map_or(0, |metadata| metadata.len()))
}

/// Compiles `linked` to a linked `wasm32-unknown-unknown` WebAssembly module at
/// `output_wasm`, and returns its size in bytes.
///
/// Mirrors [`build_native_artifact`]: when the program can reach Rust functions
/// of one or more packages, [`rust::build`] compiles them for
/// `wasm32-unknown-unknown` into a static archive in parallel with
/// `baml_wasm::compile_object`, and `baml-lld -flavor wasm` links the BAML
/// object, user Rust archive, prebuilt `libbex2_wasm_runtime.a`, and needed
/// `libstd_*.a` archives into a single `.wasm` module.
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
) -> Result<u64> {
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
    let compile = || {
        match &host_image {
            Some(image) => baml_wasm::compile_object_with_image(
                linked,
                roots,
                pack_mode,
                &wasm_opts,
                image.clone(),
            ),
            None => baml_wasm::compile_object(linked, roots, pack_mode, &wasm_opts),
        }
        .map_err(|error| anyhow!("wasm compilation failed: {error}"))
    };

    let runtime_lib = native_link::resolve_wasm_runtime_lib(config.runtime_lib)?;
    let home = rust::home_of(db, root);
    let needed_rust: Vec<_> =
        baml_wasm::reachable_user_rust_crates(linked, roots, host_image.is_some())
            .into_iter()
            .map(|needed| needed.package)
            .collect();
    let ReachableRust { packages, all } =
        sync_rust_packages(db, root, &home, linked, &needed_rust)?;
    let (wasm_obj, extras) = if packages.is_empty() {
        config
            .reporter
            .spin("Compiling", format!("BAML ({wasm_target})"));
        (compile()?, ExtraLinkInputs::default())
    } else {
        let names: Vec<&str> = packages
            .iter()
            .map(|package| package.name.as_str())
            .collect();
        config.reporter.spin(
            "Compiling",
            format!("BAML and the Rust of {} ({wasm_target})", names.join(", ")),
        );
        let (wasm_obj, extras) = std::thread::scope(|scope| {
            let baml = scope.spawn(compile);
            let rust = rust::build(&packages, &all, &home, NativeOutputKind::Executable, config);
            let baml = baml
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            (baml, rust)
        });
        (wasm_obj?, extras?)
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

    Ok(std::fs::metadata(output_wasm).map_or(0, |metadata| metadata.len()))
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

/// The packages whose Rust functions the program can reach, with their crates
/// written to disk.
#[derive(Default)]
struct ReachableRust {
    /// The packages whose Rust functions the program can reach.
    packages: Vec<RustPackage>,
    /// Also those that only the Rust of the others uses.
    all: Vec<RustPackage>,
}

/// The Rust that the program needs, with its crates written to disk.
fn reachable_rust(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &rust::Home,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
) -> Result<ReachableRust> {
    let needed: Vec<_> = baml_cranelift::reachable_user_rust_crates(linked, roots)
        .into_iter()
        .map(|needed| needed.package)
        .collect();
    sync_rust_packages(db, root, home, linked, &needed)
}

fn sync_rust_packages(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &rust::Home,
    linked: &LinkedMirProgram,
    needed: &[baml_mir_linker::PackageIdx],
) -> Result<ReachableRust> {
    if needed.is_empty() {
        return Ok(ReachableRust::default());
    }
    // The linked program has the packages in this order.
    let in_program: Vec<SourceRoot> = world_roots(db, root)
        .iter()
        .copied()
        .filter(|package| *package == root || !package.files(db).is_empty())
        .collect();
    let mut packages = Vec::new();
    let mut sources = Vec::new();
    for (source, package) in program_order(db, root, &in_program)
        .into_iter()
        .zip(&linked.packages)
    {
        if needed.contains(&package.idx) {
            sources.push(source);
            match rust::sync(db, source, home)? {
                Some(package) => packages.push(package),
                None => bail!("package `{}` has no Rust files", package.display_name),
            }
        }
    }
    // Their Rust can use the Rust of a package that BAML does not call.
    let all = rust::sync_all(db, &sources, home)?;
    Ok(ReachableRust { packages, all })
}
