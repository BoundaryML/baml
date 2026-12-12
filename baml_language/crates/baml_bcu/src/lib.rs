#![recursion_limit = "256"]

//! Pure, target-independent, Salsa-free wire format for BAML compilation units.
//!
//! This crate owns the serialized representations of BAML package artifacts —
//! both `.bmeta` ([`BcuMeta`] and [`PackageInterface`]) and `.bcu`
//! ([`BcuModule`] and [`mir`]) — along with canonical artifact envelope
//! encoding/decoding, payload digests, structural validation, and deterministic
//! sigil-free human-readable text printers.

pub mod ids;
pub mod mangle;
pub mod meta;
pub mod mir;
pub mod module;
pub mod module_text;
pub mod text;
pub mod validate;

pub use ids::{
    BcuFileId, BcuSpan, Func, FuncId, Global, GlobalId, GlobalRef, Id, SymbolTable, TableEntry,
    TypeDef, TypeDefId, TypeDefRef, WireRef,
};
pub use mangle::{
    mangle_class_symbol, mangle_enum_symbol, mangle_package_id, mangle_rust_free_fn,
    mangle_rust_method,
};
pub use meta::{
    BcuMeta, COMPILER_VERSION, ExportedAssociatedType, ExportedClassBody, ExportedFieldAttrs,
    ExportedFunction, ExportedImpl, ExportedImplOrigin, ExportedType, ExportedValue,
    ExternalCallTarget, ExternalLinkability, FunctionThrowSets, PackageInterface, ReExport,
    ThrowFact, throw_set_key,
};
pub use mir::RustFnMeta;
pub use module::{
    BcuModule, FuncKey, LocalClassDecl, LocalClassField, LocalEnumDecl, LocalEnumVariant,
    LocalFunc, LocalGlobal, LocalInterfaceDecl, LocalInterfaceField, LocalInterfaceMethod,
    LocalTypeDecl, LocalTypeDef, RustClassMeta, WellKnownType,
};
pub use validate::{
    BcuValidationError, Bounds, IdSpace, Locality, Validator, validate_local_tables,
};
