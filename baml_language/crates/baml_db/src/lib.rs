pub mod check;
pub mod db;
pub mod discovery;
pub mod dynamic;
mod linked_names;
mod macro_signature;
pub mod manifest;
pub mod outside;
pub mod program;
pub use baml_project_root as project_resolution;
pub mod stdlib_prefix;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod unit;
pub mod workspace;

pub use baml_base::*;
pub use baml_compiler_diagnostics;
pub use baml_compiler2_hir;
pub use baml_compiler2_hir_ty;
pub use baml_compiler2_mir;
pub use check::{
    NarrowedDiagnostics, ProjectDiagnostics, check_file, check_files_parallel,
    collect_compiler2_diagnostics, collect_compiler2_diagnostics_narrowed, collect_diagnostics,
    collect_package_level_diagnostics, prime_file_indexes_parallel,
};
pub use db::{
    EventCallback, LocatedDb, ProjectDatabase, SourceRootError, SourceRootSpec, canonicalize_lossy,
    locate_under,
};
pub use discovery::{
    discover_baml_files, discover_baml_files_in_tree, discover_rust_files,
    discover_rust_files_in_tree, is_rust_file,
};
pub use linked_names::{LinkedLookup, LinkedNames};
pub use outside::{home_of, home_of_folder, outside_suffix, outside_suffix_of_folder, relative};
pub use program::{
    CheckedRoot, CheckedWorld, CompileProgramError, LoweringError, ProgramPackage, ProgramPackages,
    SerializedArtifacts, SerializedProgram, WorldHasErrors, program_meta_packages,
};
pub use project_resolution::{
    BAML_SRC_DIR, BAML_TOML, BAML_WORKSPACE_TOML, find_baml_project_root,
    find_baml_project_root_from_ancestors, project_search_dir, project_source_root,
    resolve_project_search_start,
};
pub use baml_compiler2_mir::OptLevel;
pub use salsa::Setter;
#[cfg(any(test, feature = "testing"))]
pub use testing::{assert_no_diagnostic_errors, setup_test_db};
