# Regenerating CFFI protobuf clients (`baml_bridge.cffi.v1`)

Canonical `.proto` schemas live under `baml_language/crates/bridge_ctypes/types/baml_bridge/cffi/v1/`:
`baml_handle.proto`, `baml_inbound.proto`, `baml_outbound.proto`, and `baml_type.proto`.

Run these commands from the **repository root** after modifying any `.proto` file:

```sh
# Rust (prost) + Python (protoc) — driven by bridge_ctypes/build.rs.
# The vendored copy under sdks/rust is committed so the published `baml_bridge`
# crate needs neither protoc nor bridge_ctypes.
(cd baml_language && cargo build -p bridge_ctypes)
#   -> baml_language/target/.../build/bridge_ctypes-*/out/baml_bridge.cffi.v1.rs
#   -> baml_language/sdks/rust/bridge_rust/src/wire/baml_bridge.cffi.v1.rs (committed)
#   -> baml_language/sdks/python/src/baml_bridge/cffi/v1/*_pb2.py{,i} (committed)

# Node / TypeScript (protobufjs) — `@boundaryml/baml-bridge`
(cd baml_language/sdks/typescript/bridge_typescript && pnpm build:debug)
#   -> baml_language/sdks/typescript/bridge_typescript/typescript_src/proto/baml_cffi.{js,d.ts} (committed)
#
# `dist/` is gitignored and not committed. For a schema-only change (no native
# rebuild), run both proto generation and header/import tagging:
#   (cd baml_language/sdks/typescript/bridge_typescript && pnpm build:proto && pnpm build:tag-generated-files)

# TypeScript (ts-proto / buf) — `@b/pkg-proto`
(cd typescript2/pkg-proto && pnpm generate)
#   -> typescript2/pkg-proto/src/generated/baml_bridge/cffi/v1/*.ts (gitignored; generated on demand / in CI)

# Go (protoc-gen-go)
baml_language/sdks/go/baml_go/internal/cffi/generate.sh
#   -> baml_language/sdks/go/baml_go/internal/cffi/*.pb.go (committed)

# C++ (pinned vendored protoc)
(cd baml_language && cargo test -p sdkgen_cpp --test pb_generation regenerate -- --ignored --exact)
#   -> baml_language/sdks/cpp/bridge_cpp/pb/baml_bridge/cffi/v1/*.pb.{h,cc} (committed)
# Verify with:
#   (cd baml_language && cargo test -p sdkgen_cpp --test pb_generation)

# Swift (protoc-gen-swift; macOS: brew install protobuf swift-protobuf)
baml_language/sdks/swift/scripts/generate-protos.sh
#   -> baml_language/sdks/swift/Sources/BamlBridge/Proto/*.pb.swift (committed)
#   -> baml_language/sdks/swift/Sources/BamlBridge/Proto/.generated-from
#      (SHA-256 input manifest checked by CI on Linux instead of running the Swift plugin)
```

## Build-time consumers (nothing committed to regenerate)

- **Rust workspace crates** (`bridge_cffi`, `bridge_encode`, `bridge_wasm`, `bex_engine`, `baml_lsp_server`, `sys_native`, `sys_wasm`, `sdks/python/rust/bridge_python`, `sdks/typescript/bridge_typescript`, `sdks/typescript/bridge_typescript_web`, `sdks/java/bridge_java`) consume the prost types directly via `bridge_ctypes`. `sdks/rust/bridge_rust` (`baml_bridge`) is the exception because it publishes to crates.io without depending on `bridge_ctypes`.
- **C# / .NET** (`baml_language/sdks/csharp/bridge_csharp/src/Baml.Bridge.csproj`) compiles all four `.proto` files during `dotnet build` via `Grpc.Tools` and `Google.Protobuf` into `$(IntermediateOutputPath)baml_bridge/cffi/v1/*.g.cs`.

## Hand-written wire encoders / decoders

Update these by hand whenever message fields or wire tags change:

- **Java / Kotlin**: `baml_language/sdks/java/baml_bridge/src/main/java/baml_bridge/internal/ProtoReader.java` and `ProtoWriter.java`.
- **C# SDK generator type metadata**: `encode_type_metadata` in `baml_language/sdks/csharp/sdkgen_csharp/src/semantic.rs` (hand-encodes `BamlTy` wire bytes).
- **Engine trace encoder**: `baml_language/crates/bex_engine/src/trace_value_encode.rs` (mirrors outbound value and `BamlTy` protobuf tags via `prost` structs).

No generated proto client exists yet for **Ruby** (`baml_language/sdks/ruby/bridge_ruby` currently only wraps V1 CFFI lifecycle/initialization plumbing).
