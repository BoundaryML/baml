//! The symbol pool `baml generate` hands to the SDK generators, built from the
//! program's BCU files (`baml_sdkpool::pool_from_bcu`).
//!
//! The packages are the ones the compiler database lowers in process
//! ([`baml_db::lower_program_packages`]): each package's `.bmeta` and O0
//! `.bcu`, its edges, and whether it is a language package. Nothing is
//! written to or read from disk.

use anyhow::{Result, anyhow};
use baml_db::{ProjectDatabase, SourceRoot, SourceRootKind};
use baml_mir_linker::PackageKind;
use baml_sdkgen_types::SymbolPool;
use baml_sdkpool::PoolPackage;

/// The symbol pool of `root`'s program, read from its BCU files.
///
/// # Errors
///
/// When a package fails to lower, or the files do not bind into one program.
pub fn symbol_pool(db: &ProjectDatabase, root: SourceRoot) -> Result<SymbolPool> {
    let packages = baml_db::lower_program_packages(db, root)
        .map_err(|error| anyhow!("cannot lower the program to BCU files: {error}"))?;
    let index_of = |target: SourceRoot| packages.iter().position(|package| package.root == target);
    let inputs: Vec<PoolPackage<'_>> = packages
        .iter()
        .map(|package| PoolPackage {
            meta: package.meta,
            module: &package.module,
            language: match package.kind {
                PackageKind::Language(language) => Some(language),
                PackageKind::Ordinary => None,
            },
            edges: package
                .edges
                .iter()
                .filter_map(|(name, target)| Some((name.clone(), index_of(*target)?)))
                .collect(),
            // A standard-library package's paths are whole (`<builtin>/...`);
            // every other package's are relative to its root directory.
            source_dir: (package.root.kind(db) != SourceRootKind::Stdlib)
                .then(|| package.root.path(db).clone()),
            label: package.display_name.clone(),
        })
        .collect();
    let root_index =
        index_of(root).ok_or_else(|| anyhow!("the root package is not in its own program"))?;
    baml_sdkpool::pool_from_bcu(&inputs, root_index)
        .map_err(|error| anyhow!("cannot read the program's BCU files: {error}"))
}
