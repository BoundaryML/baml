#!/usr/bin/env bash
# Builds the standalone lazy-loaded sidecar `compiler.wasm` linked with a
# 16 MiB shadow stack (`--stack-first -z stack-size=16777216`) so deep BAML
# compiler inputs never overflow the wasm stack while keeping 0 bytes of
# compiler inside normal BAML wasm modules.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${ROOT_DIR}"

PROFILE="${1:-wasm-runtime}"
RUSTFLAGS="-C link-arg=--stack-first -C link-arg=-z -C link-arg=stack-size=16777216" \
  cargo build --target wasm32-unknown-unknown --profile "${PROFILE}" -p baml_wasm_compiler

TARGET_DIR="${CARGO_TARGET_DIR:-${ROOT_DIR}/target}"
OUT="${TARGET_DIR}/wasm32-unknown-unknown/${PROFILE}/baml_wasm_compiler.wasm"
SIZE="$(wc -c < "${OUT}" | tr -d '[:space:]')"
echo "Built sidecar compiler.wasm at ${OUT} (${SIZE} bytes)"
