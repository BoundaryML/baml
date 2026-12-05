#!/usr/bin/env bash
# Build the native static runtime (`libbex2_runtime.a`) and optional async I/O
# archive (`libbex2_io.a`) once before nextest runs the `pack_native_e2e` cases
# in separate processes. Mirrors `build-pack-host.sh`.
# Always enables `--features entry,checks` on `bex2_runtime` and `--features checks`
# on `bex2_io` to match `cranelift_e2e` so both suites share identical artifacts
# in `target/<profile>`.

set -euo pipefail

if [[ "${BAML_RUNTIME_LIB_PREBUILT:-}" == "1" ]]; then
  echo "==> using bex2_runtime and bex2_io staticlibs from the outer Cargo build"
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

built=0
if [[ -x "$target_dir/debug/baml-cli" ]]; then
  echo "==> cargo build -p bex2_runtime --features entry,checks && -p bex2_io --features checks (nextest pack_native_e2e setup)"
  cargo build -p bex2_runtime --features entry,checks
  cargo build -p bex2_io --features checks
  built=1
fi
if [[ -x "$target_dir/release/baml-cli" ]]; then
  echo "==> cargo build --release -p bex2_runtime --features entry,checks && -p bex2_io --features checks (nextest pack_native_e2e setup)"
  cargo build -p bex2_runtime --release --features entry,checks
  cargo build -p bex2_io --release --features checks
  built=1
fi
if [[ -x "$target_dir/fasttest/baml-cli" ]]; then
  echo "==> cargo build --profile fasttest -p bex2_runtime --features entry,checks && -p bex2_io --features checks (nextest pack_native_e2e setup)"
  cargo build --profile fasttest -p bex2_runtime --features entry,checks
  cargo build --profile fasttest -p bex2_io --features checks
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
