# C# bridge development

The managed runtime (`bridge_csharp/src/Baml.Bridge.csproj`) targets `net10.0` (C# 14.0). Run the Rust and .NET commands below from `baml_language/` unless noted otherwise.

## Testing

Unit tests for the C# code generator and the standalone git-hygiene check:

```sh
cargo test -p sdkgen_csharp --lib
cargo test -p sdk_test_csharp generated_baml_clients_are_not_tracked --lib
```

Run the full C# SDK integration suite with `nextest` (configured in `.config/nextest.toml` to run `sdk_tests/crates/csharp/setup.sh` on Unix or `setup.ps1` on Windows before executing tests):

```sh
cargo nextest run -p sdk_test_csharp
```

The setup script generates all C# fixtures via `sdk_test_codegen`, builds `bridge_cffi`, emits the ABI probe bytecode, and builds `sdk_tests/crates/csharp/Fixtures.slnx`, `Baml.Bridge.AbiLifetimeProbe`, and `Baml.Bridge.DocumentationConsumer`.

To regenerate only the fixture clients:

```sh
cargo run -p sdk_test_codegen -- csharp
```

`sdk_test_codegen` (`sdk_tests/codegen/src/csharp.rs`) invokes `sdkgen_csharp::generate_into` twice per fixture and verifies identical manifests before .NET consumers run. Generated `sdk_tests/crates/csharp/**/baml_sdk/` directories are disposable test output and must remain untracked.

## Canonical protobuf schema changes

Canonical `.proto` schemas live under `crates/bridge_ctypes/types/baml_bridge/cffi/v1/`. See [crates/bridge_ctypes/README.md](../../crates/bridge_ctypes/README.md) for the full cross-SDK regeneration checklist.

Key commands from `baml_language/`:

```sh
# Refreshes bridge_ctypes prost output, vendored Rust (sdks/rust/bridge_rust/src/wire/),
# and Python (sdks/python/src/baml_bridge/cffi/v1/).
cargo build -p bridge_ctypes

# Regenerates and verifies checked-in C++ protobuf sources.
cargo test -p sdkgen_cpp --test pb_generation regenerate -- --ignored --exact
cargo test -p sdkgen_cpp --test pb_generation
```

C#-specific schema consumers:

- `bridge_csharp/src/Baml.Bridge.csproj` and `bridge_csharp/tests/Baml.Bridge.ProtocolProbe/Baml.Bridge.ProtocolProbe.csproj` compile the four `.proto` files at build time via `Grpc.Tools` into `$(IntermediateOutputPath)baml_bridge/cffi/v1/*.g.cs` (never checked in).
- If `BamlTy` fields or wire tags change, update the hand-written `encode_type_metadata` encoder in `sdks/csharp/sdkgen_csharp/src/semantic.rs`.
- To verify Rust-produced optional host-call callback vectors against `Baml.Bridge.ProtocolProbe` (the output path must be absolute):

```sh
BAML_CSHARP_OPTIONAL_HOST_CALL_VECTORS=/tmp/optional-host-call-vectors.tsv \
  cargo run -p sdk_test_csharp --bin emit_optional_host_call_vectors
dotnet run --project sdks/csharp/bridge_csharp/tests/Baml.Bridge.ProtocolProbe/Baml.Bridge.ProtocolProbe.csproj -- \
  /tmp/optional-host-call-vectors.tsv
```

## Regenerating `BamlUnion.cs`

`bridge_csharp/src/Values/BamlUnion.cs` is a checked-in generated runtime source covering arities 2 through 32 with deterministic UTF-8 (no BOM) and LF line endings. After changing the union generator, regenerate and verify it:

```sh
dotnet run --project sdks/csharp/bridge_csharp/tools/Baml.UnionGenerator/Baml.UnionGenerator.csproj --configuration Release -- --write sdks/csharp/bridge_csharp/src/Values/BamlUnion.cs
dotnet run --project sdks/csharp/bridge_csharp/tools/Baml.UnionGenerator/Baml.UnionGenerator.csproj --configuration Release -- --check sdks/csharp/bridge_csharp/src/Values/BamlUnion.cs
```

`sdk_test_csharp` enforces the same `--check` drift gate in CI (`test_checked_in_union_runtime_source_matches_generator`).

## Release packaging and verification

- **Platform contract (`release/platforms.json`)**: Declares `artifacts.cffi` and `artifacts.csharp` as sibling records per target. C# entries define the `.NET` RID, RID-local `native_asset` filename, `consumer_runner`, and `package_policy: "rid-native"`, and require a non-experimental `artifacts.cffi` entry for the same target. A CFFI-only target does not imply a C# target and is ignored during C# assembly.
- **Native producers (`.github/workflows/build2-bridge-cffi.reusable.yaml`)**: Produces generic `bridge-cffi-<target>` workflow artifacts containing exactly three files: the native library, its `.sha256` checksum sidecar, and its `.LICENSE` file.
- **Package assembly (`.github/workflows/build2-csharp-sdk.reusable.yaml`)**: Runs `scripts/baml-csharp-release-contract stage-native` and `bridge_csharp/tools/pack-product.sh` to validate binary formats/exports, stage `runtimes/<rid>/native/<native_asset>`, write provenance (`source_sha`, `release_version`, `workflow_run_id`, and per-artifact `target`, `producer_filename`, `runtime_path`, `sha256`), pack `Baml.Bridge.csproj`, and produce a deterministic `.nupkg` via `bridge_csharp/tools/Baml.NuGetNormalizer`. Provenance deliberately excludes `github.run_attempt` so rerunning failed jobs can reuse successful CFFI producers from an earlier attempt of the same workflow run.
- **Publishing (`.github/workflows/publish2-csharp-sdk.yaml`)**: Rebinds the `csharp-product-package` artifact via `scripts/baml-csharp-release-contract verify-product` and pushes that exact `.nupkg` to nuget.org. On a repair rerun where the version already exists on nuget.org, `Baml.NuGetNormalizer compare` strips only NuGet's repository-added `.signature.p7s` and skips upload if all product-owned entries match; any product-content mismatch fails closed.
- **Post-release verification (`.github/workflows/verify-baml-language-release.reusable.yaml` -> `verify-csharp-product-slice.reusable.yaml`)**: Prepares verification fixtures (callback-vector conformance via `Baml.Bridge.ProtocolProbe`, ABI bytecode via `sdk_test_codegen emit-bytecode`, generated consumer sources via `baml_cli bridge build`, and `Baml.NuGetNormalizer --self-test`) and then exercises `Baml.Bridge.AbiLifetimeProbe`, framework-dependent and self-contained deployment (`Baml.Bridge.NuGetPackageSmoke/verify-deployment.sh`), and the full required RID matrix (including Alpine musl containers) against the assembled package. Package assembly and publishing do not depend on these verification steps.
