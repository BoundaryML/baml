# BAML Language SDKs & Bridges

This directory contains the host-language SDK code generators (`sdkgen_*`) and native runtime libraries that let applications call compiled BAML programs through type-safe generated clients.

## Generating an SDK

Use `baml bridge` (implemented in `crates/baml_cli`) to configure and build generated SDKs for a BAML project:

```bash
# Add a [bridge.<name>] entry to baml.toml
baml bridge add --language python --destination ../

# Build all bridges configured in baml.toml (generates SDK files and compiles the native shared library)
baml bridge build

# Generate SDK source files only without compiling the native shared library
baml bridge build --sdk-only

# Or build a single bridge ad hoc without modifying baml.toml
baml bridge build --language typescript/node --destination ../
```

Bridges are declared in `baml.toml` under `[bridge.<name>]`:

```toml
[bridge.my_client]
language = "python/pydantic"
destination = "../python"
naming_convention = "language" # "language" or "preserve-case" (target-dependent)
# package_name = "my_app._generated" # optional; supported for python, typescript, go, rust
```

Target-specific manifest rules:

- `naming_convention` is required: Python and Rust accept `"language"` or `"preserve-case"` (`baml bridge add` writes `"language"`); Go requires `"language"`; TypeScript requires `"preserve-case"`.
- `package_name` is optional and defaults to `baml_sdk` (supported for Python, TypeScript, Go, and Rust).
- Go bridges also require `sdk_import_path` (`--sdk-import-path <MODULE>/baml_sdk`) and accept an optional `max_typed_union_arity`.

## Supported SDKs & Bridges

| Directory | CLI `language` value(s) | Generator crate | Runtime / transport | Default native shared library |
| --- | --- | --- | --- | --- |
| `python/` | `python`, `python/pydantic`, `python/pydantic2`, `python/pydantic/v1` | `sdkgen_python_pydantic2` (`python/rust/sdkgen_python_pydantic2`) | Generated self-contained Python runtime (`ctypes`, with optional `cffi` fast path) | `baml_program.<so\|dylib\|dll>` |
| `typescript/` | `typescript`, `ts`, `typescript/node` | `sdkgen_typescript_shared` (`typescript/sdkgen_typescript_shared`) | Generated TypeScript/Node.js runtime via `koffi` | `baml_program.<so\|dylib\|dll>` |
| [`go/`](go/baml_go/README.md) | `go` | `sdkgen_go` (`go/sdkgen_go`) | `github.com/boundaryml/baml-go` (`go/baml_go`) + `bamllib` (`go/baml_go/bamllib`) via `purego` (or cgo with `-tags bamllib_cgo`) | `lib<pkg>.<so\|dylib\|dll>` |
| `rust/` | `rust` | `sdkgen_rust` (`rust/sdkgen_rust`) | `baml_native` crate (`rust/bridge_native`, imported as `baml_bridge` in generated crates) via `libloading` | `lib<crate>.<so\|dylib>` / `<crate>.dll` |

## Shared Architecture

All SDKs target the native backend (`backend = "native"`), split across three layers backed by shared crates under `baml_language/crates/`:

1. **Compiled shared library (`bex2_boundary`)**: `baml bridge build` (or `baml build --shared`) AOT-compiles the BAML program with Cranelift and links it with `bex2_boundary` into a platform shared library exporting the `baml_lib_*` C ABI. Values cross the boundary as bytes so host code never holds direct pointers into BAML memory.
2. **Code generator (`sdkgen_*`)**: Reads the program's symbol and type pool via `baml_sdkpool` and `baml_sdkgen_types`, emits per-type byte encoders/decoders and typed host wrappers, and writes the SDK directory (default `baml_sdk/`) through the shared atomic output writer.
3. **Host runtime**: Loads the compiled shared library, drives sync/async calls, cancellation, and host callbacks over `baml_lib_*`, and maps boundary errors and panics to host-language exceptions or error types.

Key shared crates in `baml_language/crates/`:

- `baml_sdkgen_types` — shared `OutputType`, `Backend`, `NamingConvention`, symbol/type definitions, and atomic output writer.
- `baml_sdkpool` — constructs the symbol pool consumed by `sdkgen_*` crates from `.bmeta` package interfaces.
- [`bex2_boundary`](../crates/bex2_boundary/README.md) — compiled BAML shared-library C ABI (`baml_lib_*`) and binary wire format.
- `bex2_embed` — embeds the BEX2 runtime and scheduler inside `bex2_boundary`.

## Testing

Run unit tests for the boundary, shared SDK crates, Rust runtime, and all four generators from `baml_language/`:

```bash
cargo nextest run \
  -p bex2_embed -p bex2_boundary \
  -p baml_sdkpool -p baml_sdkgen_types \
  -p baml_native \
  -p sdkgen_python_pydantic2 -p sdkgen_typescript_shared \
  -p sdkgen_go -p sdkgen_rust
```

Run Go runtime unit tests (still from `baml_language/`):

```bash
(cd sdks/go/baml_go && go test ./...)
(cd sdks/go/baml_go/bamllib && go test ./...)
```

End-to-end native SDK integration tests live in `baml_language/crates/baml_cli/tests/` (from `baml_language/`):

```bash
cargo nextest run -p baml_cli \
  --test symbol_pool \
  --test native_sdk_codegen \
  --test native_sdk_e2e \
  --test native_go_e2e \
  --test native_sdk_run
```

`native_sdk_e2e` and `native_go_e2e` require host toolchains configured via `BAML_NATIVE_E2E_PYTHON`, `BAML_NATIVE_E2E_NODE_MODULES`, and `BAML_NATIVE_E2E_GO` (and skip cleanly when unset).
