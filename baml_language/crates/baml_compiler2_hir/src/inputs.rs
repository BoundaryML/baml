//! Owner-set Salsa inputs read through [`crate::Db`] accessors.
//!
//! They live in this crate because it is the bottom of the compiler2 `Db`
//! trait chain. (A package served from a serialized interface instead of
//! source is not a seed: that is the root's own
//! [`baml_base::SourceRoot::interface`] field.)

/// Input: where the language packages ([`baml_base::LangPackage`]) are
/// installed — the compiler's `core`/`std`. Set once by the stdlib installer,
/// which is the one place a package is found by its manifest name.
#[salsa::input]
pub struct LangRootsInput {
    #[returns(clone)]
    pub roots: baml_base::LangRoots,
}

/// Input: the stdlib packages' resolved `PackageInterface`s from a previous
/// compile, keyed by package name; each value is `borsh(PackageInterface)`.
///
/// The value is opaque bytes rather than the typed interface because
/// `PackageInterface` lives in `baml_compiler2_hir_ty`, which depends on this
/// crate — naming it here would be a dependency cycle. `baml_compiler2_hir_ty`
/// deserializes the relevant package's bytes on a seed hit. Per-package (not
/// whole-map) bytes keep the short-circuit's deserialize cost to one package
/// per query call.
#[salsa::input]
pub struct SeededStdlibInterface {
    #[returns(ref)]
    pub by_package: std::collections::BTreeMap<String, Vec<u8>>,
}
