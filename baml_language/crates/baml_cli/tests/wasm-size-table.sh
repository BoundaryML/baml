#!/usr/bin/env bash
# Prints the `baml pack --wasm` size table in WASM_BACKEND.md ("Pack output
# sizes") as Markdown.
#
# Usage (from baml_language/):
#   crates/bex2_wasm/build-runtime-all.sh
#   cargo build -p baml_cli --bin baml-cli
#   crates/baml_cli/tests/wasm-size-table.sh [BAML_CLI]
#
# Each program in crates/baml_cli/tests/fixtures/wasm_size/ is packed against
# both runtime flavours in target/wasm-runtime/ three ways: without tree
# shaking, with tree shaking and every runtime table slot a root, and with
# tree shaking and relocation-based table roots (the default). Sizes are the
# `.wasm` file in bytes and `gzip -9` of it. "Program" is the program module
# that `baml_wasm::compile` emits before linking. A flavour that lacks a
# module the program uses is shown as `n/a`.

set -euo pipefail

workspace_root="$(cd "$(dirname "$0")/../../.." && pwd -P)"
cd "$workspace_root"

if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  case "$CARGO_TARGET_DIR" in
    /*) target_dir="$CARGO_TARGET_DIR" ;;
    *) target_dir="$workspace_root/$CARGO_TARGET_DIR" ;;
  esac
else
  target_dir="$workspace_root/target"
fi
baml_cli="${1:-$target_dir/debug/baml-cli}"
runtime_dir="$target_dir/wasm-runtime"
fixtures="$workspace_root/crates/baml_cli/tests/fixtures/wasm_size"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

export BAML_CLI_ALLOW_DIRECT=1 DEV_BAML_CLI_DISABLE_AGENT_DETECTION=1 \
  BAML_TELEMETRY=off DO_NOT_TRACK=1

# pack <file> <entry> <flavor> <out> [extra flags...]: prints the program
# module size, or fails.
pack() {
  local file="$1" entry="$2" flavor="$3" out="$4"
  shift 4
  local log
  log="$("$baml_cli" pack --wasm --wasm-runtime "$runtime_dir" --wasm-flavor "$flavor" \
    --file "$file" "$entry" -o "$out" "$@" 2>&1)" || return 1
  sed -n 's/.*program module \([0-9,]*\) bytes.*/\1/p' <<<"$log" | tr -d ,
}

kept() {
  sed -n 's/.*functions: \([0-9,]*\) kept.*/\1/p' | tr -d ,
}

size() {
  local raw gz
  raw=$(wc -c <"$1.wasm" | tr -d ' ')
  gz=$(gzip -9 -c "$1.wasm" | wc -c | tr -d ' ')
  printf '%s / %s' "$(printf "%'d" "$raw")" "$(printf "%'d" "$gz")"
}

export LC_NUMERIC=en_US.UTF-8
echo "| Program | Program module | Flavour | No tree shaking | All-slots roots | Relocation roots | Functions kept |"
echo "|---|---|---|---|---|---|---|"
for file in "$fixtures"/hello.baml "$fixtures"/arithmetic.baml "$fixtures"/classes.baml \
  "$fixtures"/json.baml "$fixtures"/futures.baml "$fixtures"/stdlib.baml "$fixtures"/reflect.baml; do
  name="$(basename "$file" .baml)"
  entry=main_test
  [[ "$name" == hello ]] && entry=main
  for flavor in full lite; do
    o="$work/$name-$flavor"
    if ! prog=$(pack "$file" "$entry" "$flavor" "$o-noshake" --wasm-no-tree-shake); then
      echo "| $name | | $flavor | n/a | n/a | n/a | |"
      continue
    fi
    pack "$file" "$entry" "$flavor" "$o-all" --wasm-table-roots all >/dev/null
    log="$("$baml_cli" pack --wasm --wasm-runtime "$runtime_dir" --wasm-flavor "$flavor" \
      --file "$file" "$entry" -o "$o-relocs" 2>&1)"
    k=$(kept <<<"$log")
    echo "| $name | $(printf "%'d" "$prog") | $flavor | $(size "$o-noshake") | $(size "$o-all") | $(size "$o-relocs") | $(printf "%'d" "$k") |"
  done
done
