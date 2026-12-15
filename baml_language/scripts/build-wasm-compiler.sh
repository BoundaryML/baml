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
BUILD_JSON="$(mktemp)"
trap 'rm -f "${BUILD_JSON}"' EXIT

cargo rustc --target wasm32-unknown-unknown --profile "${PROFILE}" \
  -p baml_wasm_compiler --crate-type staticlib \
  --message-format=json-render-diagnostics > "${BUILD_JSON}"

ARCHIVE="$(python3 -c '
import json, sys
path = ""
with open(sys.argv[1], "r", encoding="utf-8") as f:
    for line in f:
        line = line.strip()
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") == "compiler-artifact" and msg.get("target", {}).get("name") == "baml_wasm_compiler":
            for fn in msg.get("filenames", []):
                if fn.endswith(".a"):
                    path = fn
if not path:
    sys.exit("error: cargo did not report a staticlib .a artifact for baml_wasm_compiler")
print(path)
' "${BUILD_JSON}")"

OUT="$(dirname "${ARCHIVE}")/baml_wasm_compiler.wasm"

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
