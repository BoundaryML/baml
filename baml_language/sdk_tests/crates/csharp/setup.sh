#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"
workspace_root="$(cd ../../.. && pwd)"

(cd "$workspace_root" && cargo run --quiet -p sdk_test_codegen -- csharp)

(cd "$workspace_root" && cargo build -p bridge_cffi)

target_dir="${CARGO_TARGET_DIR:-$workspace_root/target}"
if [[ "$target_dir" != /* ]]; then
  target_dir="$workspace_root/$target_dir"
fi
target_dir="$(cd "$target_dir" && pwd -P)"
case "$(uname -s)" in
  Darwin) native_library="$target_dir/debug/libbridge_cffi.dylib" ;;
  *) native_library="$target_dir/debug/libbridge_cffi.so" ;;
esac

abi_probe="$workspace_root/sdks/csharp/bridge_csharp/tests/Baml.Bridge.AbiLifetimeProbe/Baml.Bridge.AbiLifetimeProbe.csproj"
abi_bytecode="$target_dir/csharp-abi-probe.bytecode"
(cd "$workspace_root" && cargo run --quiet -p sdk_test_codegen -- \
  emit-bytecode --fixture function_calls --out "$abi_bytecode")
dotnet build "$abi_probe" --configuration Debug --nologo \
  -p:BamlNativeProbeMode=Direct -p:NuGetAudit=false

dotnet build Fixtures.slnx --configuration Debug -m --nologo

dotnet build \
  "$workspace_root/sdks/csharp/bridge_csharp/tests/Baml.Bridge.DocumentationConsumer/Baml.Bridge.DocumentationConsumer.csproj" \
  --configuration Debug --nologo \
  "-p:BamlBridgeProjectReference=$workspace_root/sdks/csharp/bridge_csharp/src/Baml.Bridge.csproj" \
  "-p:BamlGeneratedSourceRoot=$(pwd)/basic_calls/baml_sdk"

if [[ -n "${NEXTEST_ENV:-}" ]]; then
  echo "SDK_TEST_CSHARP_SETUP=1" >> "$NEXTEST_ENV"
  echo "BAML_CSHARP_ABI_PROBE_BYTECODE=$abi_bytecode" >> "$NEXTEST_ENV"
  echo "BAML_BRIDGE_PATH=$native_library" >> "$NEXTEST_ENV"
fi
