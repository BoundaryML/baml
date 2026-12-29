//! Builds the programs that run macros and `comptime` code ([`baml_macros`]).

use std::path::{Path, PathBuf};

use baml_bcu::ids::FuncId;
use baml_db::{
    CheckedWorld, ProjectDatabase, SourceRoot, SourceRootKind,
    baml_compiler2_hir::package::world_files, collect_compiler2_diagnostics_narrowed,
};
use baml_macros::{BuildError, Builder, Built, Entry};

use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    project_session::CLI_OPT_LEVEL,
    reporter::Reporter,
};

/// Runs the macros and the `comptime` code of every package in `db`. What fails is reported with
/// the other errors of its file.
pub(crate) fn expand(db: &mut ProjectDatabase) {
    baml_macros::expand(db, &NativeBuilder);
}

struct NativeBuilder;

impl Builder for NativeBuilder {
    fn build(
        &self,
        db: &ProjectDatabase,
        root: SourceRoot,
        entry: &Entry,
        output: &Path,
    ) -> Result<Built, BuildError> {
        build(db, root, entry, output)
            .unwrap_or_else(|error| Err(BuildError::Other(format!("{error:#}"))))
    }

    fn cache(&self) -> Option<PathBuf> {
        Some(baml_release::baml_home().join("cache").join("macros"))
    }
}

fn build(
    db: &ProjectDatabase,
    root: SourceRoot,
    entry: &Entry,
    output: &Path,
) -> anyhow::Result<Result<Built, BuildError>> {
    let world: std::collections::HashSet<_> = world_files(db, root)
        .iter()
        .copied()
        .filter(|file| file.source_root(db).kind(db) != SourceRootKind::Stdlib)
        .collect();
    let diagnostics =
        collect_compiler2_diagnostics_narrowed(db, &|file| world.contains(&file), vec![]);
    let world = CheckedWorld::check(&diagnostics.merged, root)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let mut linked = world.compile_linked_mir(baml_bcu::mir::OptLevel::Zero)?;
    let callables = crate::pack_command::collect_native_callables(&linked);
    let find = |name: &str| {
        crate::pack_command::find_native_callable(&callables, name)?
            .ok_or_else(|| anyhow::anyhow!("`{name}` was not compiled"))
    };
    let rust_of = |function: FuncId| {
        baml_cranelift::reachable_user_rust_crates(&linked, &only(function))
            .into_iter()
            .map(|needed| needed.package)
            .collect::<Vec<_>>()
    };
    let mut refused = Vec::new();
    for (index, call) in entry.calls.iter().enumerate() {
        // `db` has only the part of `root` that its macros use. baml writes Rust
        // files for the user from what a package has, so they would lack the rest.
        let function = find(call)?.func_id;
        if rust_of(function).contains(&linked.func(function).0) {
            let what = entry.what;
            let message = format!("{what} cannot use a `rust` function of its own package yet");
            refused.push((index, message));
        }
    }
    if !refused.is_empty() {
        return Ok(Err(BuildError::Calls(refused)));
    }
    let main = find(&entry.main)?;
    let roots = only(main.func_id);
    let built = if rust_of(main.func_id).is_empty() {
        Built::FromBaml
    } else {
        Built::WithRust
    };
    crate::native_build::optimize_for_roots(&mut linked, &roots, CLI_OPT_LEVEL);
    let mode = baml_cranelift::PackMode::Single {
        func: main.func_id,
        display_name: main.display_name,
    };
    let target_triple = crate::native_link::host_target_triple();
    crate::native_build::build_native_artifact(
        db,
        root,
        &linked,
        &roots,
        Some(&mode),
        output,
        crate::native_link::NativeOutputKind::Executable,
        &NativeBuildConfig {
            target_triple: &target_triple,
            profile: NativeBuildProfile::Dev,
            opt_level: CLI_OPT_LEVEL,
            runtime_lib: None,
            std_lib_dir: None,
            rust: crate::rust::RustOptions::default(),
            reporter: &Reporter::quiet(),
        },
    )?;
    Ok(Ok(built))
}

fn only(function: FuncId) -> baml_cranelift::CompileRoots {
    baml_cranelift::CompileRoots {
        funcs: vec![function],
        types: Vec::new(),
        globals: Vec::new(),
    }
}
