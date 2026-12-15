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
cargo rustc --target wasm32-unknown-unknown --profile "${PROFILE}" \
  -p baml_wasm_compiler --crate-type staticlib

TARGET_DIR="${CARGO_TARGET_DIR:-${ROOT_DIR}/target}"
ARCHIVE="${TARGET_DIR}/wasm32-unknown-unknown/${PROFILE}/libbaml_wasm_compiler.a"
OUT="${TARGET_DIR}/wasm32-unknown-unknown/${PROFILE}/baml_wasm_compiler.wasm"

HOST_TRIPLE="$(rustc -vV | awk '/^host:/ {print $2}')"
RUST_LLD="$(rustc --print sysroot)/lib/rustlib/${HOST_TRIPLE}/bin/rust-lld"
if [ ! -x "${RUST_LLD}" ]; then
  RUST_LLD="rust-lld"
fi

# Link from the staticlib archive with explicit exports so wasm-ld --gc-sections
# dead-strips unused transitive wasm-bindgen placeholders and emits a
# zero-import standalone compiler.wasm with a 16 MiB shadow stack.
"${RUST_LLD}" -flavor wasm \
  --no-entry \
  --gc-sections \
  --stack-first \
  -z stack-size=16777216 \
  -O2 \
  --strip-all \
  --export=baml_compiler_alloc \
  --export=baml_compiler_free \
  --export=baml_compiler_compile \
  "${ARCHIVE}" \
  -o "${OUT}"

SIZE="$(wc -c < "${OUT}" | tr -d '[:space:]')"
echo "Built sidecar compiler.wasm at ${OUT} (${SIZE} bytes)"
