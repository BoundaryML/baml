//! Builds the programs that run macros ([`baml_macros`]).

use std::{path::Path, sync::atomic::AtomicBool};

use anyhow::Context as _;
use baml_db::{CheckedWorld, ProjectDatabase, SourceRoot, SourceRootKind};
use baml_macros::Built;

use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    project_session::CLI_OPT_LEVEL,
    reporter::Reporter,
    rust,
};

/// Runs the macros of every package in `db`. A macro that fails is reported with
/// the other errors of its file.
pub(crate) fn expand(db: &mut ProjectDatabase) {
    expand_until(db, &AtomicBool::new(false));
}

/// [`expand`], which stops when `is_cancelled`.
pub(crate) fn expand_until(db: &mut ProjectDatabase, is_cancelled: &AtomicBool) {
    let cache = baml_release::baml_home().join("cache").join("macros");
    let build =
        |db: &ProjectDatabase, root, world: &CheckedWorld<'_>, main: &str, output: &Path| {
            build(db, root, world, main, output).map_err(|error| format!("{error:#}"))
        };
    baml_macros::expand(db, &cache, &build, is_cancelled);
}

fn build(
    db: &ProjectDatabase,
    root: SourceRoot,
    world: &CheckedWorld<'_>,
    main: &str,
    output: &Path,
) -> anyhow::Result<Built> {
    let mut linked = world.compile_linked_mir(baml_bcu::mir::OptLevel::Zero)?;
    let callables = crate::pack_command::collect_native_callables(&linked);
    let main = crate::pack_command::find_native_callable(&callables, main)?
        .ok_or_else(|| anyhow::anyhow!("`{main}` was not compiled"))?;
    let roots = baml_cranelift::CompileRoots {
        funcs: vec![main.func_id],
        types: Vec::new(),
        globals: Vec::new(),
    };
    let built = if baml_cranelift::reachable_user_rust_crates(&linked, &roots).is_empty() {
        Built::FromBaml
    } else {
        write_manifest(db, root)?;
        start_rust(db, root)?;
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
            rust: rust::RustOptions::for_macros(),
            reporter: &Reporter::quiet(),
        },
    )?;
    Ok(built)
}

/// Makes the package at `root` one on disk. The Rust of the packages that it uses
/// is then compiled as for any project that uses them: in its folder, not in theirs.
fn write_manifest(db: &ProjectDatabase, root: SourceRoot) -> anyhow::Result<()> {
    let folder = db.root_directory(root);
    let mut dependencies = toml::Table::new();
    for edge in root.dependencies(db) {
        if edge.root.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        let path = db.root_directory(edge.root).to_string_lossy().into_owned();
        let source = toml::Table::from_iter([("path".to_string(), path.into())]);
        dependencies.insert(edge.name.to_string(), source.into());
    }
    let mut manifest = toml::toml! {
        [package]
        name = "macro_program"
    };
    manifest.insert("dependencies".to_string(), dependencies.into());
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(folder.join("baml.toml"), manifest.to_string()))
        // What nothing has used for long is removed.
        .and_then(|()| std::fs::File::open(folder)?.set_modified(std::time::SystemTime::now()))
        .with_context(|| format!("cannot write to {}", folder.display()))
}

/// Creates the Rust files of the user's packages that `root` depends on and that
/// have none yet. `baml check` creates them when there are no errors, and until
/// their Rust is written the macros that need it fail.
fn start_rust(db: &ProjectDatabase, root: SourceRoot) -> anyhow::Result<()> {
    for edge in root.dependencies(db) {
        let is_new = !db.root_directory(edge.root).join("Cargo.toml").exists();
        if edge.root.kind(db) == SourceRootKind::Workspace && is_new {
            rust::sync_all(db, &[edge.root], &rust::home_of(db, edge.root))?;
        }
    }
    Ok(())
}
