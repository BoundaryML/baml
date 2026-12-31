//! Node.js adapter for the shared TypeScript SDK generator.

use std::path::PathBuf;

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
    generate_native_with_lib_stem(pool, naming_convention, client_mode, None)
}

/// Like [`generate_native`], with an optional library filename stem (without
/// extension) baked into `_baml_native.ts` so multiple generated SDKs in the
/// same process load distinct library filenames on every OS (including
/// Windows, where `LoadLibraryW` matches loaded DLLs by basename).
pub fn generate_native_with_lib_stem(
    pool: &SymbolPool,
    naming_convention: NamingConvention,
    client_mode: ClientMode,
    lib_stem: Option<&str>,
) -> crate::GeneratedTypeScriptSdk {
    let mut generated = crate::generate(
        pool,
        naming_convention,
        crate::GeneratorConfig::new(RUNTIME_PACKAGE)
            .with_backend(crate::Backend::Native)
            .with_client_mode(client_mode),
    );
    if let Some(stem) = lib_stem
        && let Some(runtime) = generated.files.get_mut(&PathBuf::from("_baml_native.ts"))
    {
        let marker = "const DEFAULT_LIB_STEM = \"baml_program\";";
        assert!(
            runtime.contains(marker),
            "native_runtime.ts missing DEFAULT_LIB_STEM marker"
        );
        *runtime = runtime.replace(marker, &format!("const DEFAULT_LIB_STEM = {stem:?};"));
    }
    generated
}
