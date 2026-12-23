#!/usr/bin/env bash
# Builds the prebuilt wasm32-unknown-unknown static archives used by Option A
# linking (`baml pack/run/test --wasm`):
#   - `libbex2_wasm_runtime.a` (from `bex2_wasm`)
#   - `libstd_*.a` (all 22 stdlib crates)
#
# Usage:
#   ./scripts/build-wasm-libs.sh [--profile <dev|wasm-runtime>] [--out-dir <dir>]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${ROOT_DIR}"

PROFILE="wasm-runtime"
OUT_DIR=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --profile)
      PROFILE="$2"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="$2"
      shift 2
      ;;
    *)
      echo "usage: $0 [--profile <dev|wasm-runtime>] [--out-dir <dir>]" >&2
      exit 2
      ;;
  esac
done

STD_CRATES=(
  std_archive
  std_common_bindings
  std_core
  std_crypto
  std_csv
  std_env
  std_fs
  std_glob
  std_http
  std_io
  std_json
  std_net
  std_process
  std_random
  std_regex
  std_sap
  std_sys
  std_time
  std_toml
  std_url
  std_ws
  std_yaml
)

PKGS=(-p bex2_wasm)
for c in "${STD_CRATES[@]}"; do
  PKGS+=(-p "$c")
done

TARGET_DIR="${CARGO_TARGET_DIR:-}"
if [[ -z "${TARGET_DIR}" ]]; then
  TARGET_DIR="$(cargo metadata --format-version 1 --no-deps 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])' 2>/dev/null || echo "${ROOT_DIR}/target")"
fi

if [[ "${PROFILE}" == "dev" ]]; then
  cargo build --target wasm32-unknown-unknown "${PKGS[@]}"
  ART_DIR="${TARGET_DIR}/wasm32-unknown-unknown/debug"
else
  # Embed LLVM bitcode so `baml-lld -flavor wasm` performs whole-program
  # cross-archive LTO across `libbex2_wasm_runtime.a` and any linked `libstd_*.a`
  # at pack time without duplicate `std` symbols.
  RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }-C linker-plugin-lto" \
    cargo build --target wasm32-unknown-unknown --profile "${PROFILE}" "${PKGS[@]}"
  ART_DIR="${TARGET_DIR}/wasm32-unknown-unknown/${PROFILE}"
fi

if [[ -n "${OUT_DIR}" ]]; then
  mkdir -p "${OUT_DIR}"
  cp "${ART_DIR}/libbex2_wasm_runtime.a" "${OUT_DIR}/"
  for c in "${STD_CRATES[@]}"; do
    if [[ -f "${ART_DIR}/lib${c}.a" ]]; then
      cp "${ART_DIR}/lib${c}.a" "${OUT_DIR}/"
    fi
  done
  echo "Copied wasm32 runtime and stdlib archives to ${OUT_DIR}"
else
  echo "Built wasm32 runtime and stdlib archives in ${ART_DIR}"
fi
