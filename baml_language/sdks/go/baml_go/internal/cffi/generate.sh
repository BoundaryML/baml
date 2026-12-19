#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROTO_DIR="${SCRIPT_DIR}/../../../../../crates/bridge_ctypes/types"

if [ -n "${PROTOC_GEN_GO_PATH:-}" ]; then
    protoc_gen_go_dir="$(dirname "${PROTOC_GEN_GO_PATH}")"
    export PATH="${protoc_gen_go_dir}:${PATH}"
fi

if ! command -v protoc-gen-go &>/dev/null; then
    echo "ERROR: protoc-gen-go not found. Install with: go install google.golang.org/protobuf/cmd/protoc-gen-go@latest" >&2
    exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "${STAGE}"' EXIT
protoc \
    --proto_path="${PROTO_DIR}" \
    --go_out="${STAGE}" \
    --go_opt=paths=source_relative \
    "${PROTO_DIR}/baml_bridge/cffi/v1/baml_type.proto" \
    "${PROTO_DIR}/baml_bridge/cffi/v1/baml_handle.proto" \
    "${PROTO_DIR}/baml_bridge/cffi/v1/baml_inbound.proto" \
    "${PROTO_DIR}/baml_bridge/cffi/v1/baml_outbound.proto"
mv "${STAGE}"/baml_bridge/cffi/v1/*.pb.go "${SCRIPT_DIR}/"

echo "Generated Go proto files in ${SCRIPT_DIR}/"
