#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
WORKSPACE_ROOT="$(cd ../.. && pwd)"
PROTO_ROOT="$WORKSPACE_ROOT/crates/bridge_ctypes/types"
OUT_DIR="Sources/BamlBridge/Proto"

for tool in protoc protoc-gen-swift; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "error: $tool not found — install with: brew install protobuf swift-protobuf" >&2
        exit 1
    }
done

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"

protoc \
    --proto_path="$PROTO_ROOT" \
    --swift_out="$OUT_DIR" \
    --swift_opt=Visibility=Internal \
    --swift_opt=FileNaming=DropPath \
    "$PROTO_ROOT"/baml_bridge/cffi/v1/baml_handle.proto \
    "$PROTO_ROOT"/baml_bridge/cffi/v1/baml_type.proto \
    "$PROTO_ROOT"/baml_bridge/cffi/v1/baml_inbound.proto \
    "$PROTO_ROOT"/baml_bridge/cffi/v1/baml_outbound.proto

(cd "$PROTO_ROOT" && shasum -a 256 baml_bridge/cffi/v1/*.proto) > "$OUT_DIR/.generated-from"

echo "wrote $(ls "$OUT_DIR" | wc -l | tr -d ' ') files to $OUT_DIR"
