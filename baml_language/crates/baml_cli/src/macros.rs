//! Builds the programs that run macros ([`baml_macros`]).

use std::path::{Path, PathBuf};

use baml_db::{
    CheckedWorld, ProjectDatabase, SourceRoot, SourceRootKind,
    baml_compiler2_hir::package::world_files, collect_compiler2_diagnostics_narrowed,
};

use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    project_session::CLI_OPT_LEVEL,
    reporter::Reporter,
};

/// Runs the macros of every package in `db`. A macro that fails is reported with
/// the other errors of its file.
pub(crate) fn expand(db: &mut ProjectDatabase) {
    baml_macros::expand(db, &NativeBuilder);
}

struct NativeBuilder;

impl baml_macros::Builder for NativeBuilder {
    fn build(
        &self,
        db: &ProjectDatabase,
        root: SourceRoot,
        entry: &str,
        output: &Path,
    ) -> Result<(), String> {
        build(db, root, entry, output).map_err(|error| format!("{error:#}"))
    }

    fn cache(&self) -> Option<PathBuf> {
        Some(baml_release::baml_home().join("cache").join("macros"))
    }
}

fn build(db: &ProjectDatabase, root: SourceRoot, entry: &str, output: &Path) -> anyhow::Result<()> {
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
    let entry = crate::pack_command::find_native_callable(&callables, entry)?
        .ok_or_else(|| anyhow::anyhow!("`{entry}` was not compiled"))?;
    let roots = baml_cranelift::CompileRoots {
        funcs: vec![entry.func_id],
        types: Vec::new(),
        globals: Vec::new(),
    };
    crate::native_build::optimize_for_roots(&mut linked, &roots, CLI_OPT_LEVEL);
    let mode = baml_cranelift::PackMode::Single {
        func: entry.func_id,
        display_name: entry.display_name,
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
    Ok(())
}
