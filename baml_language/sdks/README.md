# BAML Language SDKs & Bridges

This directory contains the host-language runtime bridges and SDK code generators (`sdkgen_*`) that let applications call compiled BAML programs through type-safe generated clients.

## Generating an SDK

Use `baml bridge` (implemented in `baml_cli`) to configure and build generated SDKs for a BAML project:

```bash
# Add a [bridge.<name>] entry to baml.toml
baml bridge add --language python --destination ../

# Build all bridges configured in baml.toml
baml bridge build

# Or build a single bridge ad hoc without modifying baml.toml
baml bridge build --language typescript/node --destination ../
```

Bridges are declared in `baml.toml` under `[bridge.<name>]`:

```toml
[bridge.my_client]
language = "python/pydantic"
destination = "../python"
naming_convention = "language" # "language" or "preserve-case" (target-dependent)
# package_name = "my_app._generated" # supported for python, typescript, go, rust
```

Go bridges also require `sdk_import_path` (`--sdk-import-path <MODULE>/baml_sdk`) and accept an optional `max_typed_union_arity`.

## Supported SDKs & Bridges

| Directory | CLI `language` value(s) | Generator crate | Runtime bridge / transport | `sdk_tests` crate & parity env(s) |
| --- | --- | --- | --- | --- |
| [`python/`](python/README.md) | `python`, `python/pydantic`, `python/pydantic2`, `python/pydantic/v1` | `sdkgen_python_pydantic2` (`python/rust/sdkgen_python_pydantic2`) | `baml_bridge` Python package + PyO3 `baml_py` (`python/rust/bridge_python`) | `sdk_test_python_pydantic2` (`python_pydantic2`) |
| `typescript/` (Node) | `typescript`, `ts`, `typescript/node` | `sdkgen_typescript_shared` (`typescript/sdkgen_typescript_shared`) | `@boundaryml/baml-bridge` + NAPI-RS `baml_node` (`typescript/bridge_typescript`) | `sdk_test_typescript` (`typescript_node` via `vitest_node`) |
| `typescript/` (Web) | `typescript/web` | `sdkgen_typescript_shared` (`typescript/sdkgen_typescript_shared`) | `@boundaryml/baml-bridge-web` + `wasm-bindgen` (`typescript/bridge_typescript_web`) | `sdk_test_typescript_web` (`typescript_web_chromium` via `vitest_web`, `typescript_web_cloudflare_workers` via `vitest_workers`) |
| [`cpp/`](cpp/README.md) | `cpp` | `sdkgen_cpp` (`cpp/sdkgen_cpp`) | Vendored C++17 headers (`cpp/bridge_cpp`), protobuf-lite, `dlopen` of `bridge_cffi` | `sdk_test_cpp` (`cpp`) |
| [`csharp/`](csharp/README.md) | `csharp` | `sdkgen_csharp` (`csharp/sdkgen_csharp`) | `baml-bridge` / `Baml.Bridge` .NET library (`csharp/bridge_csharp`), `LibraryImport` of `bridge_cffi` | `sdk_test_csharp` (`csharp`) |
| [`go/`](go/baml_go/README.md) | `go` | `sdkgen_go` (`go/sdkgen_go`) | `github.com/boundaryml/baml-go` (`go/baml_go`), dynamic loader for `bridge_cffi` | `sdk_test_go` (`go`) |
| `java/` | `java` | `sdkgen_java` (`java/sdkgen_java`) | `com.boundaryml:baml-bridge` (`java/baml_bridge`), JNI `bridge_java`, plus `baml-bridge-kotlin` and `gradle-plugin` | `sdk_test_java` (`java`) |
| [`rust/`](rust/bridge_rust/README.md) | `rust` | `sdkgen_rust` (`rust/sdkgen_rust`) | `baml_bridge` crate (`rust/bridge_rust`), `libloading` of `bridge_cffi` | `sdk_test_rust` (`rust`) |
| `swift/` | `swift` | `sdkgen_swift` (`swift/rust/sdkgen_swift`) | `baml-swift` / `BamlBridge` SwiftPM package + `bridge_swift` staticlib (`BamlBridgeFFI.xcframework`) | `sdk_test_swift` (`swift`) |
| [`ruby/`](ruby/bridge_ruby/README.md) | _(not yet wired into `baml bridge`)_ | _(none yet)_ | Early V1 runtime bridge (`ruby/bridge_ruby`), loads `bridge_cffi` via `BAML_RUNTIME_PATH` | `sdk_test_ruby_sorbet` _(not yet in parity lint)_ |

## Shared Architecture

Every SDK is split into two layers backed by shared crates under `baml_language/crates/`:

1. **Code generator (`sdkgen_*`)**: Consumes compiler symbol/type metadata via `crates/baml_sdkgen_types`, compiles the project into BAML bytecode, embeds the bytecode and `baml.toml` metadata, and writes a self-contained host-language client directory (default `baml_sdk/`) via the shared atomic output writer.
2. **Runtime bridge**: Boots the BEX engine in the host process, marshals typed inputs/outputs, callbacks, streams, and errors across the FFI boundary, and validates exact toolchain/ABI version compatibility.

Key shared crates in `baml_language/crates/`:

- `baml_sdkgen_types` — shared `OutputType`, `NamingConvention`, symbol/type representation, output writer, and embedded-bytecode helpers.
- `bridge_cffi` — versioned C ABI (`baml_get_api_v1`) native runtime library dynamically loaded by C++, C#, Go, Ruby, and Rust, and linked by Swift, Java, Python, and TypeScript bridges.
- `bridge_ctypes` — canonical protobuf wire schemas (`crates/bridge_ctypes/types/baml_bridge/`) and Rust conversion layer.
- `bridge_encode` — shared value encoding helpers used by Python and TypeScript bridges.

## Testing & Parity

End-to-end tests for both code generators and FFI bridges live under [`../sdk_tests/`](../sdk_tests/README.md) and must be run with `cargo nextest`:

```bash
cd baml_language
cargo nextest run -p sdk_test_python_pydantic2
cargo nextest run -p sdk_test_typescript
cargo nextest run -p sdk_test_typescript_web
cargo nextest run -p sdk_test_rust
```

See [`../sdk_tests/README.md`](../sdk_tests/README.md) for fixture layout, runtime filters (`vitest_node`, `vitest_web`, `vitest_workers`), and per-target runners.

Cross-SDK test declaration parity across the 10 tracked environments (`python_pydantic2`, `typescript_node`, `typescript_web_chromium`, `typescript_web_cloudflare_workers`, `cpp`, `csharp`, `rust`, `go`, `java`, `swift`) is checked by [`tools/sdk-parity-lint`](../../tools/sdk-parity-lint/README.md) against the baseline in [`../sdk_tests/crates/parity_analysis.md`](../sdk_tests/crates/parity_analysis.md).
