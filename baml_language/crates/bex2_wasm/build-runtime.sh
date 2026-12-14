#!/usr/bin/env bash
# Builds the wasm runtime module (`runtime.wasm`) from `bex2_wasm`.
#
# Usage: crates/bex2_wasm/build-runtime.sh [--flavor NAME] [--features LIST]
#                                           [--out DIR] [--debug]
#
#   --flavor NAME     `full` (default: every standard-library crate), `lite`
#                     (no HTTP, WebSocket, regex, crypto, archive, or
#                     CSV/TOML/YAML), or
#                     `compiler` (`full` plus the compiler, for programs that
#                     call `reflect.Package.compile`).
#   --features LIST   Explicit cargo features (comma-separated); overrides the
#                     flavor. `--features ""` builds the smallest module.
#   --out DIR         Output directory (default: $CARGO_TARGET_DIR or
#                     target, then wasm-runtime/<flavor>).
#   --debug           Build with the dev profile (fast, large, with debug
#                     assertions) instead of `wasm-runtime`.
#
# Writes two modules to the output directory:
#
#   runtime.wasm          The runtime module: memory and the indirect function
#                         table exported (`--export-table`, `--growable-table`),
#                         `name` section and debug info stripped.
#   runtime.relocs.wasm   The same link with `--emit-relocs`: it keeps the
#                         `linking` and `reloc.*` sections that
#                         `baml_wasm::link` uses for `TableRoots::Relocations`.
#                         Use it as the linker's input; the linker drops those
#                         sections from its output.
#
# Only the final crate is linked twice (`cargo rustc` passes the linker
# arguments to `bex2_wasm` alone), so both variants share every dependency
# build.
#
# Set BAML_WASM_RUNTIME_PREBUILT=1 to skip the build (the nextest setup script
# runs this file; CI that already built the module sets it).

set -euo pipefail

if [[ "${BAML_WASM_RUNTIME_PREBUILT:-}" == "1" ]]; then
  echo "==> using the prebuilt wasm runtime module"
  exit 0
fi

workspace_root="$(cd "$(dirname "$0")/../.." && pwd -P)"
cd "$workspace_root"

flavor="full"
features=""
features_set=0
out=""
profile="wasm-runtime"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --flavor) flavor="$2"; shift 2 ;;
    --features) features="$2"; features_set=1; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --debug) profile="dev"; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [[ $features_set -eq 0 ]]; then
  case "$flavor" in
    full) features="archive,crypto,data-formats,http,regex,ws" ;;
    lite) features="" ;;
    compiler) features="archive,crypto,data-formats,http,regex,ws,compiler" ;;
    *) echo "unknown flavor: $flavor (expected full, lite, or compiler)" >&2; exit 2 ;;
  esac
fi

if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  case "$CARGO_TARGET_DIR" in
    /*) target_dir="$CARGO_TARGET_DIR" ;;
    *) target_dir="$workspace_root/$CARGO_TARGET_DIR" ;;
  esac
else
  target_dir="$workspace_root/target"
fi
[[ -n "$out" ]] || out="$target_dir/wasm-runtime/$flavor"
mkdir -p "$out"

profile_dir="$profile"
[[ "$profile" == "dev" ]] && profile_dir="debug"
artifact="$target_dir/wasm32-unknown-unknown/$profile_dir/bex2_wasm.wasm"

link_args=(-C link-arg=--export-table -C link-arg=--growable-table)

build() {
  local extra=("$@")
  cargo rustc -p bex2_wasm --lib --crate-type cdylib \
    --target wasm32-unknown-unknown --profile "$profile" \
    --no-default-features --features "$features" \
    -- "${link_args[@]}" "${extra[@]}"
}

echo "==> building runtime.wasm (flavor $flavor, features '$features', profile $profile)"
build -C link-arg=--strip-debug -C link-arg=--strip-all
cp "$artifact" "$out/runtime.wasm"

echo "==> building runtime.relocs.wasm (--emit-relocs)"
build -C link-arg=--emit-relocs -C link-arg=--strip-debug
cp "$artifact" "$out/runtime.relocs.wasm"

for f in runtime.wasm runtime.relocs.wasm; do
  raw=$(wc -c < "$out/$f" | tr -d ' ')
  gz=$(gzip -9 -c "$out/$f" | wc -c | tr -d ' ')
  echo "    $out/$f: $raw bytes, $gz gzipped"
done
