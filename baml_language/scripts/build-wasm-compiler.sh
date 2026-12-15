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

OUT="${ROOT_DIR}/target/wasm32-unknown-unknown/${PROFILE}/baml_wasm_compiler.wasm"
echo "Built sidecar compiler.wasm at ${OUT} ($(wc -c < "${OUT}") bytes)"
