//! Node.js adapter for the shared TypeScript SDK generator.

use baml_sdkgen_types::SymbolPool;
pub use baml_sdkgen_types::{ClientMode, NamingConvention, OutputType};

const RUNTIME_PACKAGE: &str = "@boundaryml/baml-bridge";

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
        naming_convention,
        crate::GeneratorConfig::new(RUNTIME_PACKAGE)
            .with_backend(crate::Backend::Native)
            .with_client_mode(client_mode),
    )
}
