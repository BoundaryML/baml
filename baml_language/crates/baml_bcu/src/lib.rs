#![recursion_limit = "256"]

macro_rules! artifact_methods {
    ($ty:ident, $kind:ident, $ext:literal) => {
        impl $ty {
            #[doc = concat!("Wrap this `", $ext, "` payload in a versioned, integrity-checked")]
            pub fn encode_artifact(&self) -> Result<Vec<u8>, baml_artifact::Error> {
                baml_artifact::encode(baml_artifact::ArtifactKind::$kind, self)
            }

            #[doc = concat!("Validate and decode a `", $ext, "` payload from a versioned")]
            pub fn decode_artifact(bytes: &[u8]) -> Result<Self, baml_artifact::Error> {
                baml_artifact::decode(baml_artifact::ArtifactKind::$kind, bytes)
            }

            #[doc = concat!("SHA-256 digest over the canonical Borsh payload of this [`", stringify!($ty), "`].")]
            pub fn payload_digest(&self) -> baml_type::wire::Digest {
                use sha2::Digest as _;
                let bytes = borsh::to_vec(self).unwrap_or_else(|_| {
                    unreachable!(concat!("a ", stringify!($ty), " always serializes"))
                });
                sha2::Sha256::digest(&bytes).into()
            }
        }
    };
}

pub mod deterministic;
pub mod ids;
pub mod mangle;
pub mod meta;
pub mod mir;
pub mod module;
pub mod module_text;
pub mod rust_abi;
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
    BcuModule, BcuModuleTables, FuncKey, LocalClassDecl, LocalClassField, LocalEnumDecl,
    LocalEnumVariant, LocalFunc, LocalGlobal, LocalInterfaceDecl, LocalInterfaceField,
    LocalInterfaceMethod, LocalTypeDecl, LocalTypeDef, NotDeterministic, RustClassMeta,
    WellKnownType,
};
pub use rust_abi::{RustCallAbi, ScalarAbi};
pub use validate::{BcuValidationError, Bounds, IdSpace, validate_local_tables};
