//! The pack-time manifest: facts about exported functions, generic classes,
//! interfaces, and recursive aliases that the run-time export table does not
//! carry, computed by `baml_build::boundary_manifest` from the linked MIR and
//! linked into the shared library as two symbols, `baml_boundary_manifest`
//! (Borsh-encoded [`BoundaryManifest`] bytes) and `baml_boundary_manifest_len`
//! (`usize`).
//!
//! The schema lives in [`bex2_abi::boundary_manifest`] so the writer
//! (`baml_build`) and reader (`bex2_boundary`) share one typed definition with
//! strict load-time validation and zero untyped JSON key lookups.

pub use bex2_abi::boundary_manifest::{
    BOUNDARY_MANIFEST_VERSION, BoundaryManifest as Manifest, BoundaryManifestError, ManifestAlias,
    ManifestBound, ManifestCoverage, ManifestFunction as FunctionFacts, ManifestGenericClass,
    ManifestGenericSig, ManifestImplFacts, ManifestInterface, ManifestInterfaceField,
    ManifestInterfaceMethod, ManifestInterfaceParam, ManifestLiteral,
    ManifestNotExported as NotExported, ManifestProjectionImpl, ManifestTy, QualifiedPath,
};

pub fn parse(bytes: &[u8]) -> Result<Manifest, String> {
    Manifest::decode(bytes).map_err(|e| e.to_string())
}
