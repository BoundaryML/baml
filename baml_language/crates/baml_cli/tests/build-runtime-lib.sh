#!/usr/bin/env bash
# Build the native static runtime (`libbex2_runtime.a`) and all 20 per-capability
# stdlib archives (`libstd_*.a`) in one unified Cargo invocation before nextest
# runs the `pack_native_e2e` cases in separate processes. Mirrors `build-pack-host.sh`.
# Always enables `bex2_runtime/entry,bex2_runtime/checks` to match `cranelift_e2e`
# so both suites share identical artifacts in `target/<profile>`.

set -euo pipefail

if [[ "${BAML_RUNTIME_LIB_PREBUILT:-}" == "1" ]]; then
  echo "==> using bex2_runtime and std_* staticlibs from the outer Cargo build"
  exit 0
fi

workspace_root="$(cd "$(dirname "$0")/../../.." && pwd -P)"
cd "$workspace_root"

if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  if [[ "$CARGO_TARGET_DIR" = /* ]]; then
    target_dir="$CARGO_TARGET_DIR"
  else
    target_dir="$workspace_root/$CARGO_TARGET_DIR"
  fi
else
  target_dir="$workspace_root/target"
fi

pkgs=(
  -p bex2_runtime
  -p bex2_boundary
  -p baml_native_compiler
  -p std_core
  -p std_env
  -p std_io
  -p std_sys
  -p std_process
  -p std_fs
  -p std_net
  -p std_http
  -p std_ws
  -p std_json
  -p std_time
  -p std_random
  -p std_regex
  -p std_crypto
  -p std_csv
  -p std_toml
  -p std_url
  -p std_yaml
  -p std_glob
  -p std_archive
  -p std_sap
)

built=0
if [[ -x "$target_dir/debug/baml-cli" ]]; then
  echo "==> cargo build -p bex2_runtime -p bex2_boundary -p std_* --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library (nextest pack_native_e2e setup)"
  cargo build "${pkgs[@]}" --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library
  built=1
fi
if [[ -x "$target_dir/release/baml-cli" ]]; then
  echo "==> cargo build --release -p bex2_runtime -p bex2_boundary -p std_* --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library (nextest pack_native_e2e setup)"
  cargo build --release "${pkgs[@]}" --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library
  built=1
fi
if [[ -x "$target_dir/fasttest/baml-cli" ]]; then
  echo "==> cargo build --profile fasttest -p bex2_runtime -p bex2_boundary -p std_* --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library (nextest pack_native_e2e setup)"
  cargo build --profile fasttest "${pkgs[@]}" --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library
  built=1
fi

if [[ "$built" -eq 0 ]]; then
  # Cross-target (`target/<triple>/<profile>/baml-cli`) or custom profile:
  # leave `BAML_RUNTIME_LIB_PREBUILT` unset so the test's locked fallback builds
  # for the exact `CARGO_BIN_EXE_baml-cli` directory.
  echo "==> no standard-profile baml-cli found under $target_dir; deferring to test fallback"
  exit 0
fi

: "${NEXTEST_ENV:?nextest did not provide NEXTEST_ENV}"
printf 'BAML_RUNTIME_LIB_PREBUILT=1\n' >> "$NEXTEST_ENV"
