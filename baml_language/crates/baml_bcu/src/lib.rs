//! Pure, target-independent, Salsa-free wire format for BAML compilation units.
//!
//! This crate owns the serialized representations of BAML package artifacts —
//! starting with `.bmeta` ([`BcuMeta`] and [`PackageInterface`]) — along with
//! canonical artifact envelope encoding/decoding, payload digests, and a
//! deterministic human-readable text printer.

pub mod meta;
pub mod text;

pub use meta::{
    BcuMeta, COMPILER_VERSION, ExportedAssociatedType, ExportedClassBody, ExportedFieldAttrs,
    ExportedFunction, ExportedImpl, ExportedImplOrigin, ExportedType, ExportedValue,
    ExternalCallTarget, ExternalLinkability, FunctionThrowSets, PackageInterface, ReExport,
    ThrowFact, throw_set_key,
};
