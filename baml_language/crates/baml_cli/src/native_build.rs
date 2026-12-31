//! Builds a BAML program: an executable, a shared library, or a WebAssembly
//! module, for every command that makes one.
//!
//! [`Program::build`] compiles the `LinkedMirProgram` with `baml_cranelift` or
//! `baml_wasm` and links it with the prebuilt runtime and standard library. If
//! the program can reach a Rust function of a package, [`rust`] compiles that
//! package's Rust at the same time. Otherwise no Rust tool runs.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use baml_bcu::{FuncId, mir::OptLevel};
use baml_cranelift::{
    CompileOptions, CompileRoots, NativeObject, PackMode, RuntimeProfile, TargetTriple,
};
use baml_db::{
    ProjectDatabase, SourceRoot,
    baml_compiler2_hir::package::{program_order, world_roots},
};
use baml_mir_linker::LinkedMirProgram;
use baml_native_plan::reach::{ReachableSet, analyze_closed, analyze_program};
use baml_wasm::WasmObject;

use crate::{
    native_link::{self, ExtraLinkInputs, LinkSymbols, NativeOutputKind},
    reporter::Reporter,
    rust::{self, RustOptions, RustPackage},
    wasm_build::convert_pack_mode,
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
    opt: OptLevel,
) {
    if opt == OptLevel::Zero {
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

/// Checks that every item of the root package can be compiled to machine
/// code. Does not touch the disk.
pub(crate) fn check_native_readonly(linked: &LinkedMirProgram) -> Result<()> {
    let roots = CompileRoots::root_package(linked);
    let target = TargetTriple(native_link::host_target_triple());
    let options = native_options(crate::project_session::CLI_OPT_LEVEL);
    baml_cranelift::compile(linked, &roots, None, &target, &options)
        .map_err(|error| anyhow!("native compilation check failed: {error}"))?;
    Ok(())
}

fn native_options(opt_level: OptLevel) -> CompileOptions {
    CompileOptions {
        opt_level,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    }
}

/// A linked program, optimized for the functions that it is built for.
pub(crate) struct Program<'db> {
    db: &'db ProjectDatabase,
    root: SourceRoot,
    pub linked: LinkedMirProgram,
    pub roots: CompileRoots,
    /// What its command line runs. `None` if it has none.
    pub entry: Option<PackMode>,
    opt_level: OptLevel,
}

/// What [`Program::build`] makes.
pub(crate) enum Artifact<'a> {
    Executable,
    /// A library that exports only `baml_lib_*`, with its boundary manifest.
    SharedLibrary {
        manifest: &'a str,
        boundary_lib: Option<&'a Path>,
    },
    /// A `wasm32-unknown-unknown` module.
    Wasm {
        wasm_opt: bool,
    },
}

pub(crate) struct Built {
    pub size_bytes: u64,
    /// Whether the program can compile packages at run time. A WebAssembly module
    /// then needs the sidecar `compiler.wasm`.
    pub reaches_runtime_compile: bool,
}

enum Object {
    Native(NativeObject),
    Wasm(WasmObject),
}

impl<'db> Program<'db> {
    /// `linked` is not optimized yet.
    pub(crate) fn new(
        db: &'db ProjectDatabase,
        root: SourceRoot,
        mut linked: LinkedMirProgram,
        roots: CompileRoots,
        entry: Option<PackMode>,
        opt_level: OptLevel,
    ) -> Self {
        optimize_for_roots(&mut linked, &roots, opt_level);
        Self {
            db,
            root,
            linked,
            roots,
            entry,
            opt_level,
        }
    }

    /// The program that has only what `entry` runs.
    pub(crate) fn with_entry(
        db: &'db ProjectDatabase,
        root: SourceRoot,
        linked: LinkedMirProgram,
        entry: PackMode,
        opt_level: OptLevel,
    ) -> Self {
        let roots = function_roots(match &entry {
            PackMode::Single { func, .. } => vec![*func],
            PackMode::Subcommands(targets) => targets.iter().map(|target| target.func).collect(),
        });
        Self::new(db, root, linked, roots, Some(entry), opt_level)
    }

    /// Compiles and links the program to `output_path`.
    pub(crate) fn build(
        &self,
        artifact: &Artifact<'_>,
        output_path: &Path,
        config: &NativeBuildConfig<'_>,
    ) -> Result<Built> {
        // The thread that compiles the BAML cannot have the database.
        let Self {
            linked,
            roots,
            entry,
            ..
        } = self;
        let triple = config.target_triple;
        let runtime_lib = match artifact {
            Artifact::Executable => {
                native_link::resolve_runtime_lib(config.runtime_lib, triple, config.ignore_env)?
            }
            Artifact::SharedLibrary { boundary_lib, .. } => {
                native_link::resolve_boundary_lib(*boundary_lib, config.runtime_lib, triple)?
            }
            Artifact::Wasm { .. } => native_link::resolve_wasm_runtime_lib(config.runtime_lib)?,
        };
        let output_kind = match artifact {
            Artifact::SharedLibrary { .. } => NativeOutputKind::SharedLibrary,
            Artifact::Executable | Artifact::Wasm { .. } => NativeOutputKind::Executable,
        };

        let reach = analyze_program(linked, roots);
        let home = rust::home_of(self.db, self.root);
        let ReachableRust { packages, all } =
            reachable_rust(self.db, self.root, &home, linked, &reach)?;
        let opt_level = self.opt_level;
        let compile = || match artifact {
            Artifact::Wasm { .. } => {
                let entry = entry
                    .as_ref()
                    .map(|entry| convert_pack_mode(roots, entry))
                    .transpose()?;
                let options = baml_wasm::CompileOptions {
                    opt_level,
                    profile: baml_wasm::RuntimeProfile::Release,
                    emit_names: config.profile == NativeBuildProfile::Dev,
                    preemption_polls: true,
                    export_functions: false,
                };
                let entry = entry.as_ref();
                baml_wasm::compile_object_reachable(linked, roots, &reach, entry, &options)
                    .map(Object::Wasm)
                    .map_err(|error| anyhow!("wasm compilation failed: {error}"))
            }
            Artifact::Executable | Artifact::SharedLibrary { .. } => {
                let target = TargetTriple(triple.to_string());
                let options = native_options(opt_level);
                let entry = entry.as_ref();
                baml_cranelift::compile_reachable(linked, roots, &reach, entry, &target, &options)
                    .map(Object::Native)
                    .map_err(|error| anyhow!("compilation failed: {error}"))
            }
        };
        let (object, mut extras) = if packages.is_empty() {
            config
                .reporter
                .spin("Compiling", format!("BAML ({triple})"));
            (compile()?, ExtraLinkInputs::default())
        } else {
            let names: Vec<&str> = packages
                .iter()
                .map(|package| package.name.as_str())
                .collect();
            config.reporter.spin(
                "Compiling",
                format!("BAML and the Rust of {} ({triple})", names.join(", ")),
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

        let release = config.profile == NativeBuildProfile::Release;
        let reaches_runtime_compile = match &object {
            Object::Wasm(object) => {
                let std_libs = native_link::resolve_wasm_std_libs(
                    object.needed_rust_crates.iter().map(String::as_str),
                    config.std_lib_dir,
                    &runtime_lib,
                )?;
                config.reporter.spin("Linking", format!("wasm ({triple})"));
                native_link::link_wasm_artifact(
                    object,
                    &runtime_lib,
                    &std_libs,
                    &extras,
                    output_path,
                    release,
                    matches!(artifact, Artifact::Wasm { wasm_opt: true }),
                    object.reaches_runtime_compile,
                    &object.rust_fn_symbols,
                )?;
                object.reaches_runtime_compile
            }
            Object::Native(object) => {
                let mut std_libs = native_link::resolve_std_libs(
                    object.needed_rust_crates.iter().map(String::as_str),
                    config.std_lib_dir,
                    &runtime_lib,
                    triple,
                    config.ignore_env,
                )?;
                if object.reaches_runtime_compile {
                    std_libs.push(native_link::resolve_native_compiler_lib(
                        &runtime_lib,
                        triple,
                        config.ignore_env,
                    )?);
                }
                // The linker reads the manifest's object from here.
                let manifest_dir = tempfile::Builder::new()
                    .prefix("baml-manifest-")
                    .tempdir()?;
                let (what, symbols) = match artifact {
                    Artifact::SharedLibrary { manifest, .. } => {
                        let path = manifest_dir.path().join("manifest.o");
                        std::fs::write(&path, manifest_object(manifest, triple)?)?;
                        extras.objects.push(path);
                        let exports = LinkSymbols::ExportOnly(native_link::BOUNDARY_EXPORTS);
                        ("shared library", exports)
                    }
                    Artifact::Executable | Artifact::Wasm { .. } => ("binary", LinkSymbols::Strip),
                };
                config
                    .reporter
                    .spin("Linking", format!("{what} ({triple})"));
                native_link::link_native_artifact(
                    object,
                    &runtime_lib,
                    &std_libs,
                    &extras,
                    output_path,
                    triple,
                    output_kind,
                    release,
                    symbols,
                )?;
                object.reaches_runtime_compile
            }
        };
        Ok(Built {
            size_bytes: std::fs::metadata(output_path).map_or(0, |metadata| metadata.len()),
            reaches_runtime_compile,
        })
    }
}

/// Roots that are functions only.
pub(crate) fn function_roots(funcs: Vec<FuncId>) -> CompileRoots {
    CompileRoots {
        funcs,
        ..CompileRoots::default()
    }
}

/// The object file with the boundary manifest of a shared library as data.
fn manifest_object(manifest: &str, triple: &str) -> Result<Vec<u8>> {
    baml_cranelift::emit_rodata_blob_object(
        &TargetTriple(triple.to_string()),
        "baml_boundary_manifest",
        "baml_boundary_manifest_len",
        manifest.as_bytes(),
    )
    .map_err(|error| anyhow!("manifest object emission failed: {error}"))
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
    reach: &ReachableSet,
) -> Result<ReachableRust> {
    let needed: Vec<_> = reach.user_rust_packages().collect();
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
        let roots = function_roots(vec![main.func_id]);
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
        let callables = crate::pack_command::collect_native_callables(&linked);
        let main = crate::pack_command::find_native_callable(&callables, "main")
            .expect("find main")
            .expect("main exists");
        let unused = crate::pack_command::find_native_callable(&callables, "unused_helper")
            .expect("find unused_helper")
            .expect("unused_helper exists");
        let roots = function_roots(vec![main.func_id]);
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
