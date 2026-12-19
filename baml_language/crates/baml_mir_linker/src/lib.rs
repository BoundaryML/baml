mod bind;
pub mod dynamic;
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

pub use dynamic::{LinkedDynamicProgram, MountedPackageInput, link_dynamic, stub_bcu_from_meta};
pub use optimize::{
    inline::{MAX_CALLEE_SIZE, MAX_DEPTH, MAX_GROWTH},
    optimize, optimize_with_options,
};
pub use types::{
    LinkedFile, LinkedMirProgram, LinkedPackage, MirLinkError, MirPackageInput, PackageEdge,
    PackageIdx, PackageKind,
};

pub fn link(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
) -> Result<LinkedMirProgram, MirLinkError> {
    let (meta_digests, bound_deps) = bind::validate_and_bind(inputs, root_package)?;
    let init_order = order::compute_init_order(inputs)?;
    let mut program =
        relocate::link_and_relocate(inputs, root_package, &meta_digests, &bound_deps, init_order)?;
    rust_values::add_rust_values(&mut program);

    if cfg!(debug_assertions)
        && let Err(err) = program.validate()
    {
        panic!("LinkedMirProgram invariant violated after link: {err}");
    }

    Ok(program)
}
