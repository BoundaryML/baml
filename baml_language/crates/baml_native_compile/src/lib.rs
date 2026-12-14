//! Front end and MIR link of `reflect.Package.compile` for the ahead-of-time
//! backends.
//!
//! A packed program that can reach `Package.compile` carries a [`HostImage`]:
//! the interface (`.bmeta`) and O0 compilation unit (`.bcu`) of every package
//! in its link, in link order, plus the precompiled standard-library
//! interfaces. [`compile`] type-checks new source against that image (and
//! against previously compiled dynamic packages), lowers it to a `.bcu`, and
//! links it after the host packages with `baml_mir_linker`. The result, a
//! [`CompiledPackage`], holds a [`LinkedMirProgram`] for the code generator
//! together with the facts the code generator and the runtime need to place
//! the new package's declarations in the running program:
//!
//! - Every host declaration keeps, in the new link, the `PackageIdx`,
//!   `TypeDefId`, `GlobalId`, `FuncId`, impl-rule index, and file id it has in
//!   the host's own link, because the linker assigns ids by prefix sums in
//!   package order and the host packages come first, unchanged.
//! - Declarations of packages that are not part of the host (the new package
//!   and any dynamic packages it mounts) have ids in this link that are not
//!   their ids in the running program. [`CompiledPackage::origins`] says which
//!   packages those are and [`CompiledPackage::id_map`] relocates their ids
//!   to the ranges the runtime reserved for them.
//!
//! The crate builds for `wasm32-unknown-unknown`, where the compiler runs
//! inside the program's own module. See `WASM_BACKEND.md`, "Runtime
//! compilation", for the whole design.
//!
//! [`LinkedMirProgram`]: baml_mir_linker::LinkedMirProgram

mod compile;
mod diagnostic;
#[cfg(feature = "codegen")]
pub mod emit;
mod ids;
mod image;

pub use compile::{
    CompileRequest, CompiledPackage, DynamicPackage, PackageOrigin, PackageRef, compile,
};
pub use diagnostic::{
    Diagnostic, DiagnosticAnnotation, DiagnosticDetails, DiagnosticHighlight,
    DiagnosticHighlightKind, DiagnosticPhase, DiagnosticRelatedInfo, DiagnosticSeverity,
    SourceSpan,
};
pub use ids::{IdExtent, IdMap, IdMapError, IdRanges, RuntimeBases};
pub use image::{HostImage, HostImageError, HostPackage};
