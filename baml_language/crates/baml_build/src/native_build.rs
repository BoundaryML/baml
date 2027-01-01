use std::path::Path;

use baml_cranelift::{CompileOptions, CompileRoots, PackMode, RuntimeProfile, TargetTriple};
use baml_db::{ProjectDatabase, SourceRoot};
use baml_mir_linker::LinkedMirProgram;
use baml_native_plan::reach::{ReachableSet, analyze_closed, analyze_program};
use bex2_abi::boundary_manifest::BoundaryManifest;

use crate::{
    error::{Result, ResultExt as _, build_err},
    native_link::{self, ExtraLinkInputs, NativeOutputKind},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeBuildProfile {
    Dev,
    Release,
}

/// Progress reporting hook used during native and WASM builds.
pub trait BuildReporter: Sync {
    fn spin(&self, verb: &str, detail: String);
}

/// No-op [`BuildReporter`] for tests and non-interactive callers.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopReporter;

impl BuildReporter for NoopReporter {
    fn spin(&self, _verb: &str, _detail: String) {}
}

/// Prepared user-Rust build ready to run in parallel with BAML codegen.
pub struct PreparedRust<'a> {
    pub package_names: Vec<String>,
    pub build: Box<dyn FnOnce(NativeOutputKind) -> Result<ExtraLinkInputs> + Send + 'a>,
}

/// Hook for compiling user-authored Rust packages reachable from a BAML build.
pub trait RustBuilder: Sync {
    fn prepare<'a>(
        &'a self,
        db: &'a ProjectDatabase,
        root: SourceRoot,
        linked: &'a LinkedMirProgram,
        reach: &'a ReachableSet,
    ) -> Result<Option<PreparedRust<'a>>>;
}

/// [`RustBuilder`] that succeeds when no user Rust packages are reachable and
/// errors if one is required.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopRustBuilder;

impl RustBuilder for NoopRustBuilder {
    fn prepare<'a>(
        &'a self,
        _db: &'a ProjectDatabase,
        _root: SourceRoot,
        linked: &'a LinkedMirProgram,
        reach: &'a ReachableSet,
    ) -> Result<Option<PreparedRust<'a>>> {
        if let Some(pkg) = reach.user_rust_packages().next() {
            return Err(build_err!(
                "package `{}` requires a Rust builder, but none was configured",
                linked.package(pkg).display_name
            ));
        }
        Ok(None)
    }
}

#[derive(Clone, Copy)]
pub struct NativeBuildConfig<'a> {
    pub target_triple: &'a str,
    pub profile: NativeBuildProfile,
    pub opt_level: baml_bcu::mir::OptLevel,
    pub runtime_lib: Option<&'a Path>,
    pub std_lib_dir: Option<&'a Path>,
    /// Whether the tools and libraries that environment variables name (`BAML_CC`,
    /// `BAML_RUNTIME_LIB`) are for another target.
    pub ignore_env: bool,
    pub reporter: &'a dyn BuildReporter,
    pub rust_builder: &'a dyn RustBuilder,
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
pub fn optimize_for_roots(
    linked: &mut LinkedMirProgram,
    roots: &CompileRoots,
    opt: baml_bcu::mir::OptLevel,
) {
    if opt == baml_bcu::mir::OptLevel::Zero {
        return;
    }
    let reach = analyze_closed(linked, roots);
    if reach.has_runtime_compile() {
        baml_mir_linker::optimize_with_active(linked, opt, baml_env::hotswap_enabled(), None);
        return;
    }
    let active = reach.active_func_mask(linked.funcs.len());
    baml_mir_linker::prune_inactive_function_bodies(linked, &active);
    baml_mir_linker::optimize_with_active(linked, opt, baml_env::hotswap_enabled(), Some(&active));
}

pub fn check_native_readonly(
    linked: &LinkedMirProgram,
    opt_level: baml_bcu::mir::OptLevel,
) -> Result<()> {
    let roots = CompileRoots::root_package(linked);
    let options = CompileOptions {
        opt_level,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };
    let target = TargetTriple(native_link::host_target_triple());
    baml_cranelift::compile(linked, &roots, None, &target, &options)
        .map_err(|error| build_err!("native compilation check failed: {error}"))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn build_native_artifact(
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
    let reach = analyze_program(linked, roots);
    let compile = || {
        baml_cranelift::compile_reachable(linked, roots, &reach, pack_mode, &target, &options)
            .map_err(|error| build_err!("compilation failed: {error}"))
    };

    let runtime_lib = native_link::resolve_runtime_lib(
        config.runtime_lib,
        config.target_triple,
        config.ignore_env,
    )?;
    let (object, mut extras) = match config.rust_builder.prepare(db, root, linked, &reach)? {
        None => {
            config
                .reporter
                .spin("Compiling", format!("BAML ({})", config.target_triple));
            (compile()?, ExtraLinkInputs::default())
        }
        Some(prepared) => {
            config.reporter.spin(
                "Compiling",
                format!("BAML and the Rust of {}", prepared.package_names.join(", ")),
            );
            let (object, extras) = std::thread::scope(|scope| {
                let baml = scope.spawn(compile);
                let rust = (prepared.build)(output_kind);
                let baml = baml
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                (baml, rust)
            });
            (object?, extras?)
        }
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
/// `baml_lib_*`, embedding the Borsh-encoded `manifest` as `.rodata` symbols
/// (`baml_boundary_manifest` / `baml_boundary_manifest_len`) and linking
/// against `libbex2_boundary.a` (which embeds `bex2_runtime`).
#[allow(clippy::too_many_arguments)]
pub fn build_native_boundary_shared_library(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    manifest: &BoundaryManifest,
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
    let reach = analyze_program(linked, roots);
    let compile = || {
        baml_cranelift::compile_reachable(linked, roots, &reach, None, &target, &options)
            .map_err(|error| build_err!("compilation failed: {error}"))
    };

    let (object, mut extras) = match config.rust_builder.prepare(db, root, linked, &reach)? {
        None => {
            config
                .reporter
                .spin("Compiling", format!("BAML ({})", config.target_triple));
            (compile()?, ExtraLinkInputs::default())
        }
        Some(prepared) => {
            config.reporter.spin(
                "Compiling",
                format!("BAML and the Rust of {}", prepared.package_names.join(", ")),
            );
            let (object, extras) = std::thread::scope(|scope| {
                let baml = scope.spawn(compile);
                let rust = (prepared.build)(NativeOutputKind::SharedLibrary);
                let baml = baml
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                (baml, rust)
            });
            (object?, extras?)
        }
    };

    let manifest_bytes = manifest
        .encode()
        .context("boundary manifest encoding failed")?;
    let manifest_obj = baml_cranelift::emit_rodata_blob_object(
        &target,
        "baml_boundary_manifest",
        "baml_boundary_manifest_len",
        &manifest_bytes,
    )
    .map_err(|error| build_err!("manifest object emission failed: {error}"))?;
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
/// `output_wasm`, and returns whether it needs the sidecar `compiler.wasm`, to
/// compile packages at run time.
#[allow(clippy::too_many_arguments)]
pub fn build_wasm_linked_module(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    pack_mode: Option<&baml_wasm::PackMode>,
    output_wasm: &Path,
    config: &NativeBuildConfig<'_>,
    run_wasm_opt: bool,
) -> Result<bool> {
    let wasm_opts = baml_wasm::CompileOptions {
        opt_level: config.opt_level,
        profile: baml_wasm::RuntimeProfile::Release,
        emit_names: config.profile == NativeBuildProfile::Dev,
        preemption_polls: true,
        export_functions: false,
    };
    let wasm_target = native_link::WASM_TARGET_TRIPLE;
    let reach = analyze_program(linked, roots);
    let compile = || {
        baml_wasm::compile_object_reachable(linked, roots, &reach, pack_mode, &wasm_opts)
            .map_err(|error| build_err!("wasm compilation failed: {error}"))
    };

    let runtime_lib = native_link::resolve_wasm_runtime_lib(config.runtime_lib)?;
    let (wasm_obj, extras) = match config.rust_builder.prepare(db, root, linked, &reach)? {
        None => {
            config
                .reporter
                .spin("Compiling", format!("BAML ({wasm_target})"));
            (compile()?, ExtraLinkInputs::default())
        }
        Some(prepared) => {
            config.reporter.spin(
                "Compiling",
                format!(
                    "BAML and the Rust of {} ({wasm_target})",
                    prepared.package_names.join(", ")
                ),
            );
            let (wasm_obj, extras) = std::thread::scope(|scope| {
                let baml = scope.spawn(compile);
                let rust = (prepared.build)(NativeOutputKind::Executable);
                let baml = baml
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                (baml, rust)
            });
            (wasm_obj?, extras?)
        }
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
        wasm_obj.reaches_runtime_compile,
        &wasm_obj.rust_fn_symbols,
    )?;

    Ok(wasm_obj.reaches_runtime_compile)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_linked(src: &str) -> (tempfile::TempDir, LinkedMirProgram) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let src_dir = tmp.path().join("baml_src");
        std::fs::create_dir_all(&src_dir).expect("mkdir baml_src");
        let main_path = src_dir.join("main.baml");
        std::fs::write(&main_path, src).expect("write main.baml");

        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root = db
            .add_source_root(baml_db::SourceRootSpec::new(
                tmp.path(),
                baml_db::SourceRootKind::Workspace,
            ))
            .expect("add root");
        db.add_or_update_files_in(root, [(main_path.as_path(), src)])
            .expect("add file");
        let world = baml_db::CheckedWorld::collect(&db, root).expect("check");
        let linked = world
            .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
            .expect("compile_linked_mir");
        (tmp, linked)
    }

    fn find_root_func(linked: &LinkedMirProgram, name: &str) -> baml_bcu::FuncId {
        let pkg = linked.package(linked.root_package);
        pkg.func_range
            .clone()
            .map(baml_bcu::FuncId::new)
            .find(|&fid| {
                matches!(
                    &linked.func(fid).1.key,
                    baml_bcu::FuncKey::Free(wire)
                        if wire.namespace().is_empty() && wire.name().as_str() == name
                )
            })
            .unwrap_or_else(|| panic!("function `{name}` not found"))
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
        let main_fid = find_root_func(&linked, "main");
        let roots = CompileRoots {
            funcs: vec![main_fid],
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
        baml_wasm::compile_object(&linked, &roots, None, &opts)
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
        let main_fid = find_root_func(&linked, "main");
        let unused_fid = find_root_func(&linked, "unused_helper");
        let roots = CompileRoots {
            funcs: vec![main_fid],
            types: Vec::new(),
            globals: Vec::new(),
        };
        optimize_for_roots(&mut linked, &roots, baml_bcu::mir::OptLevel::Two);
        let unused_body = match &linked.func(unused_fid).1.body.kind {
            baml_bcu::mir::MirFunctionKind::Bytecode(body) => body,
            other => panic!("expected bytecode body, got {other:?}"),
        };
        assert!(
            unused_body.blocks.is_empty(),
            "unreachable helper in closed-world program should be pruned before O2"
        );
    }
}
