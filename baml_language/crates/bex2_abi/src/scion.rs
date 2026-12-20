//! A scion: what the compiler makes from a link unit for the runtime to
//! graft into a running program.
//!
//! Both native (Cranelift) and WebAssembly compilers produce a [`Scion`]:
//! the same [`ArenaImage`] for declarations, read-only constants, mutable
//! static data, and fixups, paired with [`ScionCode`] carrying either native
//! machine code + stack maps or a dynamic `.wasm` module + site table.

use bex2_heap_types::ImageTypeId;
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{ArenaImage, ImageAddress, RuntimeAbi};

/// Reflection metadata for one local `InterfaceObject` baked into a [`Scion`]:
/// its associated-type names (in `AssocIndex` order) and its `requires`
/// super-interface list (each referencing a `TypeDesc::Interface` in
/// `ArenaImage::contents.types`).
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ScionInterfaceMeta {
    pub interface: ImageAddress,
    pub assoc_names: Vec<String>,
    pub requires: Vec<ImageTypeId>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Scion {
    pub image: ArenaImage,
    /// What the runtime symbols the image's fixups name stand for. Only a
    /// runtime with the same one can graft the scion.
    pub runtime_abi: RuntimeAbi,
    /// How many global variable slots of its own the image needs (`OwnGlobal`
    /// offsets `< own_globals`).
    pub own_globals: u32,
    /// Optional `$init` function in `ImageSection::Text` to run when
    /// initializing the grafted package.
    pub init_fn: Option<ImageAddress>,
    /// Associated-type names and `requires` edges for local interfaces baked
    /// into `image`.
    pub interface_meta: Vec<ScionInterfaceMeta>,
    /// Backend-specific executable code payload and GC metadata.
    pub code: ScionCode,
}

/// Executable code payload and GC frame metadata for a [`Scion`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ScionCode {
    /// Native machine code baked directly into `image.contents.text`.
    Native {
        arch: ScionArch,
        /// Where each function holds collector-visible values at each call.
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
        /// Encoded `.wasm` module bytes.
        wasm_bytes: Vec<u8>,
        /// Number of slots this module occupies in `__indirect_function_table`.
        table_len: u32,
        /// Encoded `bex2_heap_types::site_table` for stackless GC/suspend frames.
        site_table: Vec<u8>,
    },
}

/// The processor architecture a native scion's machine code is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ScionArch {
    Aarch64,
    X86_64,
}

/// The stack maps of one native function.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct FunctionStackMaps {
    /// Byte offset of the function from the start of the code.
    pub function: u64,
    pub sites: Vec<StackMapSite>,
}

/// The collector-visible stack slots live across one native call.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StackMapSite {
    /// Byte offset of the call's return address from the start of the
    /// function.
    pub return_offset: u32,
    /// Encoded stack-pointer-relative slot offsets, in the encoding
    /// `bex2_heap::StackMaps` reads.
    pub slots: Vec<u32>,
}

/// One live package node sent from `bex2_runtime` to a dynamic scion compiler
/// (`baml_wasm_compiler` or `baml_native_compiler`).
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ScionMountedPackage {
    /// Opaque unique package identity (e.g. live `ThinPtr<PackageObject>` address).
    pub id: u64,
    /// Claimed/display name of the package.
    pub name: String,
    /// `Some(lang_name)` if this is a built-in language package (`"baml"`, `"reflect"`, ...).
    pub lang_name: Option<String>,
    /// Serialized `PackageInterface` bytes from `PackageObject::surface`.
    pub interface_bytes: Vec<u8>,
    /// Outgoing dependency edges `(edge_name, target_id)`.
    pub edges: Vec<(String, u64)>,
}

/// Binary Borsh request passed from `bex2_runtime` to a dynamic scion compiler.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ScionCompileRequest {
    /// Package name for the newly compiled package.
    pub package_name: String,
    /// Source files: `(package_relative_path, content)`.
    pub files: Vec<(String, String)>,
    /// Reachable live packages (host stdlib + mounted/transitive packages).
    pub nodes: Vec<ScionMountedPackage>,
    /// Caller's direct mount edges `(alias, node_id)`.
    pub direct_mounts: Vec<(String, u64)>,
}

/// Structured compilation diagnostic returned by a dynamic scion compiler.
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

/// Binary Borsh response returned by a dynamic scion compiler.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ScionCompileResponse {
    Ok(Box<Scion>),
    Err(Vec<ScionCompileDiagnostic>),
}
