//! Pure, Salsa-free parallel MIR linker and post-link O2 optimizer over
//! [`baml_bcu::BcuModule`] artifacts.
//!
//! # Pipeline
//!
//! 1. **Phase 1 (sequential, O(packages + exports))**: validate module
//!    integrity and `.bmeta` digests, bind each package's dependency
//!    [`baml_type::wire::Locator`] table to [`PackageIdx`], compute package
//!    `$init` topological order (permitting cycles among `$init`-less language
//!    prelude packages), compute global ID prefix sums, and construct read-only
//!    canonical export maps.
//! 2. **Phase 2 (100% parallel via `rayon`)**: resolve every package's imports
//!    against the read-only export maps, relocate all local tables, MIR bodies,
//!    and `implements` rules into global ID space, and concatenate in
//!    deterministic `PackageIdx(0..N)` order into [`LinkedMirProgram`].
//! 3. **Phase 3 (100% parallel via `rayon`)**: [`optimize`] runs Salsa-free
//!    open-world coherence devirtualization, cross-package inlining (including
//!    higher-order closure inlining), and post-inline
//!    CFG cleanup.

mod bind;
pub mod dynamic;
pub mod escape;
mod optimize;
mod order;
mod relocate;
mod rust_values;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod types;
mod validate;

#[cfg(test)]
mod o2_tests;
#[cfg(test)]
mod tests;

pub use dynamic::{DynamicPackageOrigin, LinkedDynamicProgram, MountedPackageInput, link_dynamic};
pub use optimize::{
    inline::{MAX_CALLEE_SIZE, MAX_DEPTH, MAX_GROWTH},
    optimize, optimize_with_active, optimize_with_options, prune_inactive_function_bodies,
};
pub use types::{
    LinkedFile, LinkedMirProgram, LinkedPackage, MirLinkError, MirPackageInput, PackageEdge,
    PackageIdx, PackageKind,
};

/// Link a closed set of compiled [`baml_bcu::BcuModule`] packages into a
/// global-ID-addressed [`LinkedMirProgram`].
pub fn link(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
) -> Result<LinkedMirProgram, MirLinkError> {
    link_packages(inputs, root_package, false)
}

/// [`link`], where every package but the root may be a source-less stub made by
/// [`link_dynamic`] if `has_stub_packages`.
fn link_packages(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
    has_stub_packages: bool,
) -> Result<LinkedMirProgram, MirLinkError> {
    let (meta_digests, bound_deps) = bind::validate_and_bind(inputs, root_package)?;
    let init_order = order::compute_init_order(inputs)?;
    let mut program = relocate::link_and_relocate(
        inputs,
        root_package,
        &meta_digests,
        &bound_deps,
        init_order,
        has_stub_packages,
    )?;
    rust_values::add_rust_values(&mut program);

    if cfg!(debug_assertions)
        && let Err(err) = program.validate()
    {
        panic!("LinkedMirProgram invariant violated after link: {err}");
    }

    Ok(program)
}
