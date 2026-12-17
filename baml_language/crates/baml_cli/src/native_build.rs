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
    /// For `baml pack`.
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
