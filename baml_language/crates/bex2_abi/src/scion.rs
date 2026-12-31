pub use baml_type::dynamic_compile::{
    CompilerRequest, CompilerResponse, DiagnosticAnnotation, DiagnosticHighlight,
    DiagnosticRelatedInfo, DiagnosticSeverity, DynamicCompileRequest, MacroRuns, MacroStep,
    MountedPackageNode, UnitDiagnostic,
};
use bex2_heap_types::ImageTypeId;
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{ArenaImage, ImageAddress, RuntimeAbi};

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ScionInterfaceMeta {
    pub interface: ImageAddress,
    pub assoc_names: Vec<String>,
    pub requires: Vec<ImageTypeId>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Scion {
    pub image: ArenaImage,
    pub runtime_abi: RuntimeAbi,
    pub own_globals: u32,
    pub init_fn: Option<ImageAddress>,
    pub interface_meta: Vec<ScionInterfaceMeta>,
    pub diagnostics: Vec<UnitDiagnostic>,
    pub code: ScionCode,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ScionCode {
    Native {
        arch: ScionArch,
        stack_maps: Vec<FunctionStackMaps>,
    },
    /// WebAssembly module instantiated by the host against shared linear memory,
    /// shared `__indirect_function_table`, and immutable base globals
    /// (`__baml_ro_base`, `__baml_data_base`, `__baml_table_base`,
    /// `__baml_site_base`).
    ///
    /// `image.contents.text` is empty; `ImageSection::Text` offsets denote
    /// function table offsets relative to `__baml_table_base`.
    Wasm {
        wasm_bytes: Vec<u8>,
        table_len: u32,
        site_table: Vec<u8>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ScionArch {
    Aarch64,
    X86_64,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct FunctionStackMaps {
    pub function: u64,
    pub sites: Vec<StackMapSite>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StackMapSite {
    /// Byte offset of the call's return address from the start of the
    /// function.
    pub return_offset: u32,
    /// Encoded stack-pointer-relative slot offsets, in the encoding
    /// `bex2_heap::StackMaps` reads.
    pub slots: Vec<u32>,
}

/// What a compiler that makes scions answers.
pub type ScionCompileResponse = CompilerResponse<Box<Scion>>;
