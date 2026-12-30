//! Node.js adapter for the shared TypeScript SDK generator.

use std::{collections::HashMap, path::PathBuf};

use baml_sdkgen_types::SymbolPool;
pub use baml_sdkgen_types::{ClientMode, NamingConvention, OutputType};

const RUNTIME_PACKAGE: &str = "@boundaryml/baml-bridge";

pub fn to_source_code(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    naming_convention: NamingConvention,
) -> HashMap<PathBuf, String> {
    crate::to_source_code(
        pool,
        baml_bytecode,
        naming_convention,
        crate::GeneratorConfig::new(RUNTIME_PACKAGE),
    )
}

pub fn to_source_code_with_bytecode(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    naming_convention: NamingConvention,
) -> HashMap<PathBuf, String> {
    to_source_code(pool, baml_bytecode, naming_convention)
}

pub fn to_source_code_with_bytecode_and_metadata(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    embedded_baml_toml: &str,
    naming_convention: NamingConvention,
) -> HashMap<PathBuf, String> {
    crate::to_source_code_with_metadata(
        pool,
        baml_bytecode,
        Some(embedded_baml_toml),
        naming_convention,
        crate::GeneratorConfig::new(RUNTIME_PACKAGE),
    )
}

/// Build the Node SDK for the native back end (`backend = "native"`): the
/// same classes and layout, with functions that call the program compiled to
/// a shared library (`baml pack --native --shared`). See `native.rs`.
pub fn generate_native(
    pool: &SymbolPool,
    naming_convention: NamingConvention,
    client_mode: ClientMode,
) -> crate::GeneratedTypeScriptSdk {
    crate::generate(
        pool,
        &[],
        None,
        naming_convention,
        crate::GeneratorConfig::new(RUNTIME_PACKAGE)
            .with_backend(crate::Backend::Native)
            .with_client_mode(client_mode),
    )
}
