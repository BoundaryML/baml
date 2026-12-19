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
    pub code: ScionCode,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ScionCode {
    Native {
        arch: ScionArch,
        stack_maps: Vec<FunctionStackMaps>,
    },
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
    pub return_offset: u32,
    pub slots: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ScionMountedPackage {
    pub id: u64,
    pub name: String,
    pub lang_name: Option<String>,
    pub interface_bytes: Vec<u8>,
    pub edges: Vec<(String, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ScionCompileRequest {
    pub package_name: String,
    pub files: Vec<(String, String)>,
    pub nodes: Vec<ScionMountedPackage>,
    pub direct_mounts: Vec<(String, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ScionCompileDiagnostic {
    pub code: String,
    pub message: String,
    pub title: Option<String>,
    pub phase: Option<String>,
    pub primary_label: Option<String>,
    pub file: Option<String>,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ScionCompileResponse {
    Ok(Box<Scion>),
    Err(Vec<ScionCompileDiagnostic>),
}
