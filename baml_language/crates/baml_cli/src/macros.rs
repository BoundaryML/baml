//! Builds the programs that run macros ([`baml_macros`]).

use std::path::{Path, PathBuf};

use baml_bcu::{ids::FuncId, mir::MirFunctionKind};
use baml_db::{
    CheckedWorld, ProjectDatabase, SourceRoot, SourceRootKind,
    baml_compiler2_hir::package::world_files, collect_compiler2_diagnostics_narrowed,
};
use baml_macros::{BuildError, Builder, Entry};
use baml_mir_linker::{LinkedMirProgram, PackageKind};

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

impl Builder for NativeBuilder {
    fn build(
        &self,
        db: &ProjectDatabase,
        root: SourceRoot,
        entry: &Entry,
        output: &Path,
    ) -> Result<(), BuildError> {
        match build(db, root, entry, output) {
            Ok(refused) if refused.is_empty() => Ok(()),
            Ok(refused) => Err(BuildError::Calls(refused)),
            Err(error) => Err(BuildError::Other(format!("{error:#}"))),
        }
    }

    fn cache(&self) -> Option<PathBuf> {
        Some(baml_release::baml_home().join("cache").join("macros"))
    }
}

/// Builds the program, or returns the calls it may not have, with a message each.
fn build(
    db: &ProjectDatabase,
    root: SourceRoot,
    entry: &Entry,
    output: &Path,
) -> anyhow::Result<Vec<(usize, String)>> {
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
    let mut refused = Vec::new();
    for (index, call) in entry.calls.iter().enumerate() {
        if let Some(what) = effect_of(&linked, find(call)?.func_id) {
            let message =
                format!("a macro cannot use {what}: it can only look at the code it is given");
            refused.push((index, message));
        }
    }
    if !refused.is_empty() {
        return Ok(refused);
    }
    let main = find(&entry.main)?;
    let roots = only(main.func_id);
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
    Ok(vec![])
}

fn only(function: FuncId) -> baml_cranelift::CompileRoots {
    baml_cranelift::CompileRoots {
        funcs: vec![function],
        types: Vec::new(),
        globals: Vec::new(),
    }
}

/// What outside the program `function` can use, if anything.
fn effect_of(linked: &LinkedMirProgram, function: FuncId) -> Option<&'static str> {
    let reach = baml_native_plan::reach::analyze_with(
        linked,
        &only(function),
        baml_native_plan::reach::ReachOptions {
            runtime_compile_natives: true,
            open_world: false,
        },
    );
    if reach.has_runtime_compile() {
        return Some("`reflect.Package.compile`");
    }
    let active = reach.active_func_mask(linked.funcs.len());
    linked
        .funcs
        .iter()
        .zip(active)
        .filter(|(_, active)| *active)
        .find_map(|((package, function), _)| {
            let MirFunctionKind::Builtin {
                rust: Some(rust), ..
            } = &function.body.kind
            else {
                return None;
            };
            match rust.crate_name.as_ref().map(baml_db::Name::as_str) {
                Some("std_fs" | "std_glob" | "std_archive") => Some("files"),
                Some("std_http" | "std_net" | "std_ws") => Some("the network"),
                Some("std_process") => Some("other programs"),
                Some("std_env") => Some("environment variables"),
                _ => matches!(linked.package(*package).kind, PackageKind::Ordinary)
                    .then_some("`rust` functions"),
            }
        })
}
