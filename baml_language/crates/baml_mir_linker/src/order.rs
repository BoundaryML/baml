//! Phase 1 package `$init` topological ordering.
//!
//! Matches `baml_linker/src/order.rs` and [`baml_base::package_order::init_order`]
//! exactly: reachability is taken across all edges in the package graph, so
//! cycles among `$init`-less language prelude packages are permitted, while
//! mutual reachability between two `$init`-bearing packages returns
//! [`MirLinkError::InitCycle`].

use crate::types::{MirLinkError, MirPackageInput, PackageIdx};

/// Compute the deterministic initialization order for all packages with
/// `module.init_func.is_some()`.
pub(crate) fn compute_init_order(
    inputs: &[MirPackageInput<'_>],
) -> Result<Vec<PackageIdx>, MirLinkError> {
    let edges: Vec<Vec<usize>> = inputs
        .iter()
        .map(|pkg| pkg.edges.iter().map(|e| e.target.as_usize()).collect())
        .collect();
    let members: Vec<usize> = inputs
        .iter()
        .enumerate()
        .filter_map(|(idx, pkg)| pkg.module.init_func.is_some().then_some(idx))
        .collect();

    baml_base::package_order::init_order(&edges, &members)
        .map(|order| order.into_iter().map(PackageIdx::of).collect())
        .map_err(|cycle| MirLinkError::InitCycle {
            packages: vec![
                inputs[cycle.package].display_name.clone(),
                inputs[cycle.other].display_name.clone(),
            ],
        })
}
