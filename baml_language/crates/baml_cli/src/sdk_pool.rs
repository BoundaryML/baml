//! Build the SDK generators' [`SymbolPool`] from a checked database via each
//! package's `.bmeta` interface alone (`baml_sdkpool::pool_from_bmeta`).

use anyhow::{Result, anyhow};
use baml_db::{ProjectDatabase, SourceRoot};
use baml_mir_linker::PackageKind;
use baml_sdkgen_types::SymbolPool;
use baml_sdkpool::PoolPackage;

/// The symbol pool of `root`'s program, read purely from `.bmeta` interfaces.
pub fn symbol_pool(db: &ProjectDatabase, root: SourceRoot) -> Result<SymbolPool> {
    let program = baml_db::program_meta_packages(db, root);
    let inputs: Vec<PoolPackage<'_>> = program
        .packages
        .iter()
        .map(|package| PoolPackage {
            meta: package.artifacts,
            language: match package.kind {
                PackageKind::Language(lang) => Some(lang),
                PackageKind::Ordinary => None,
            },
            edges: package
                .edges
                .iter()
                .map(|edge| (edge.name.clone(), edge.target.as_usize()))
                .collect(),
            label: package.display_name.clone(),
        })
        .collect();
    baml_sdkpool::pool_from_bmeta(&inputs, program.root.as_usize())
        .map_err(|err| anyhow!("failed to build SDK symbol pool from .bmeta: {err}"))
}
