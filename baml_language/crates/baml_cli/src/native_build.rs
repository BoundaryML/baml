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
use baml_mir_linker::LinkedMirProgram;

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
    pub opt_level: baml_bcu::mir::OptLevel,
    pub runtime_lib: Option<&'a Path>,
    pub std_lib_dir: Option<&'a Path>,
    pub rust: RustOptions,
    /// Whether this is a program that runs macros, whose own folder the user does
    /// not know.
    pub for_macros: bool,
    /// Whether the tools and libraries that environment variables name (`BAML_CC`,
    /// `BAML_RUNTIME_LIB`) are for another target.
    pub ignore_env: bool,
    pub reporter: &'a Reporter,
}

/// Prunes unreachable MIR function bodies relative to `roots` and optimizes
/// only the remaining reachable closure at `opt`.
///
/// Running reachability before post-link O2 avoids spending devirtualization,
/// inlining, and intra-function optimization work on thousands of dead stdlib
/// and workspace dependency functions. When `roots` can reach
/// `reflect.Package.compile`, both Cranelift and Wasm later re-run reachability
/// in `open_world` mode (seeding built-in language packages and dynamic scion
/// targets), so body pruning is skipped and the full linked program is
/// optimized instead.
pub(crate) fn optimize_for_roots(
    linked: &mut LinkedMirProgram,
    roots: &CompileRoots,
    opt: baml_bcu::mir::OptLevel,
) {
    if opt == baml_bcu::mir::OptLevel::Zero {
        return;
    }
    let reach = baml_native_plan::reach::analyze_with(
        linked,
        roots,
        baml_native_plan::reach::ReachOptions {
            runtime_compile_natives: true,
            open_world: false,
        },
    );
    if reach.has_runtime_compile() {
        baml_mir_linker::optimize_with_active(linked, opt, baml_env::hotswap_enabled(), None);
        return;
    }
    let active = reach.active_func_mask(linked.funcs.len());
    baml_mir_linker::prune_inactive_function_bodies(linked, &active);
    baml_mir_linker::optimize_with_active(linked, opt, baml_env::hotswap_enabled(), Some(&active));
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
        opt_level: config.opt_level,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let target = TargetTriple(config.target_triple.to_string());
    let compile = || {
        baml_cranelift::compile(linked, roots, pack_mode, &target, &options)
            .map_err(|error| anyhow!("compilation failed: {error}"))
    };

    let runtime_lib = native_link::resolve_runtime_lib(
        config.runtime_lib,
        config.target_triple,
        config.ignore_env,
    )?;
    let home = rust::home_of(db, root);
    let ReachableRust { packages, all } = reachable_rust(db, root, &home, linked, roots)?;
    let (object, mut extras) = if packages.is_empty() {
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
    extras.ignore_env = config.ignore_env;

    let mut std_libs = native_link::resolve_std_libs(
        object.needed_rust_crates.iter().map(String::as_str),
        config.std_lib_dir,
        &runtime_lib,
        config.target_triple,
        config.ignore_env,
    )?;
    if object.reaches_runtime_compile {
        std_libs.push(native_link::resolve_native_compiler_lib(
            &runtime_lib,
            config.target_triple,
            config.ignore_env,
        )?);
    }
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

/// Compiles `linked` to a `--shared` boundary shared library exporting only
/// `baml_lib_*`, embedding `manifest_json` as `.rodata` symbols
/// (`baml_boundary_manifest` / `baml_boundary_manifest_len`) and linking
/// against `libbex2_boundary.a` (which embeds `bex2_runtime`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_native_boundary_shared_library(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    manifest_json: &str,
    boundary_lib_explicit: Option<&Path>,
    output_path: &Path,
    config: &NativeBuildConfig<'_>,
) -> Result<u64> {
    let options = CompileOptions {
        opt_level: config.opt_level,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let target = TargetTriple(config.target_triple.to_string());
    let boundary_lib = native_link::resolve_boundary_lib(
        boundary_lib_explicit,
        config.runtime_lib,
        config.target_triple,
    )?;
    let compile = || {
        baml_cranelift::compile(linked, roots, None, &target, &options)
            .map_err(|error| anyhow!("compilation failed: {error}"))
    };

    let home = rust::home_of(db, root);
    let ReachableRust { packages, all } = reachable_rust(db, root, &home, linked, roots)?;
    let (object, mut extras) = if packages.is_empty() {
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
            let rust = rust::build(
                &packages,
                &all,
                &home,
                NativeOutputKind::SharedLibrary,
                config,
            );
            let baml = baml
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            (baml, rust)
        });
        (object?, extras?)
    };

    let manifest_obj = baml_cranelift::emit_rodata_blob_object(
        &target,
        "baml_boundary_manifest",
        "baml_boundary_manifest_len",
        manifest_json.as_bytes(),
    )
    .map_err(|error| anyhow!("manifest object emission failed: {error}"))?;
    let manifest_dir = tempfile::Builder::new()
        .prefix("baml-manifest-")
        .tempdir()?;
    let manifest_path =
        manifest_dir
            .path()
            .join(if native_link::is_windows_msvc(config.target_triple) {
                "manifest.obj"
            } else {
                "manifest.o"
            });
    std::fs::write(&manifest_path, &manifest_obj)?;
    extras.objects.push(manifest_path);
    extras.ignore_env = config.ignore_env;

    let mut std_libs = native_link::resolve_std_libs(
        object.needed_rust_crates.iter().map(String::as_str),
        config.std_lib_dir,
        &boundary_lib,
        config.target_triple,
        config.ignore_env,
    )?;
    if object.reaches_runtime_compile {
        std_libs.push(native_link::resolve_native_compiler_lib(
            &boundary_lib,
            config.target_triple,
            config.ignore_env,
        )?);
    }

    config.reporter.spin(
        "Linking",
        format!("shared library ({})", config.target_triple),
    );
    native_link::link_native_artifact(
        &object,
        &boundary_lib,
        &std_libs,
        &extras,
        output_path,
        config.target_triple,
        NativeOutputKind::SharedLibrary,
        config.profile == NativeBuildProfile::Release,
        native_link::LinkSymbols::ExportOnly(native_link::BOUNDARY_EXPORTS),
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
        opt_level: config.opt_level,
        profile: baml_wasm::RuntimeProfile::Release,
        emit_names: config.profile == NativeBuildProfile::Dev,
        preemption_polls: true,
        export_functions: false,
    };
    let wasm_target = native_link::WASM_TARGET_TRIPLE;
    let can_compile = baml_wasm::reaches_runtime_compile(linked, roots);
    let compile = || {
        if can_compile {
            baml_wasm::compile_object_with_image(linked, roots, pack_mode, &wasm_opts, Vec::new())
        } else {
            baml_wasm::compile_object(linked, roots, pack_mode, &wasm_opts)
        }
        .map_err(|error| anyhow!("wasm compilation failed: {error}"))
    };

    let runtime_lib = native_link::resolve_wasm_runtime_lib(config.runtime_lib)?;
    let home = rust::home_of(db, root);
    let needed_rust: Vec<_> = baml_wasm::reachable_user_rust_crates(linked, roots, can_compile)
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
        can_compile,
        &wasm_obj.rust_fn_symbols,
    )?;

    Ok(std::fs::metadata(output_wasm).map_or(0, |metadata| metadata.len()))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn load_linked(src: &str) -> (tempfile::TempDir, LinkedMirProgram) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let src_dir = tmp.path().join("baml_src");
        std::fs::create_dir_all(&src_dir).expect("mkdir baml_src");
        std::fs::write(src_dir.join("main.baml"), src).expect("write main.baml");
        let session = crate::project_session::ProjectSession::open(Some(tmp.path()), None, "build")
            .expect("open session");
        let world = baml_db::CheckedWorld::collect(&session.db, session.package).expect("check");
        let linked = world
            .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
            .expect("compile_linked_mir");
        (tmp, linked)
    }

    #[test]
    fn optimize_for_roots_preserves_open_world_bodies_for_reflect_package_compile() {
        let (_tmp, mut linked) = load_linked(
            r#"
function helper() -> int { 41 + 1 }
function main() -> int throws unknown {
    let pkg = reflect.Package.compile({ "a.baml": "function f() -> int { 1 }" });
    let _ = pkg.diagnostics();
    1
}
"#,
        );
        let callables = crate::pack_command::collect_native_callables(&linked);
        let main = crate::pack_command::find_native_callable(&callables, "main")
            .expect("find main")
            .expect("main exists");
        let roots = CompileRoots {
            funcs: vec![main.func_id],
            types: Vec::new(),
            globals: Vec::new(),
        };
        optimize_for_roots(&mut linked, &roots, baml_bcu::mir::OptLevel::Two);

        let opts = baml_wasm::CompileOptions {
            opt_level: baml_bcu::mir::OptLevel::Two,
            profile: baml_wasm::RuntimeProfile::Release,
            emit_names: false,
            preemption_polls: true,
            export_functions: false,
        };
        baml_wasm::compile_object_with_image(&linked, &roots, None, &opts, Vec::new())
            .expect("wasm open-world compile must succeed after optimize_for_roots");
    }

    #[test]
    fn optimize_for_roots_prunes_unreachable_bodies_when_closed_world() {
        let (_tmp, mut linked) = load_linked(
            r#"
function unused_helper(x: int) -> int { x + 1 }
function main() -> int { 42 }
"#,
        );
        let callables = crate::pack_command::collect_native_callables(&linked);
        let main = crate::pack_command::find_native_callable(&callables, "main")
            .expect("find main")
            .expect("main exists");
        let unused = crate::pack_command::find_native_callable(&callables, "unused_helper")
            .expect("find unused_helper")
            .expect("unused_helper exists");
        let roots = CompileRoots {
            funcs: vec![main.func_id],
            types: Vec::new(),
            globals: Vec::new(),
        };
        optimize_for_roots(&mut linked, &roots, baml_bcu::mir::OptLevel::Two);
        let unused_body = match &linked.func(unused.func_id).1.body.kind {
            baml_bcu::mir::MirFunctionKind::Bytecode(body) => body,
            other => panic!("expected bytecode body, got {other:?}"),
        };
        assert!(
            unused_body.blocks.is_empty(),
            "unreachable helper in closed-world program should be pruned before O2"
        );
    }
}
