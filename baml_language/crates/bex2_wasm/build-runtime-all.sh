#!/usr/bin/env bash
# Builds every runtime flavor (`full`, `lite`, and `compiler`) into
# target/wasm-runtime/<flavor>/. The nextest setup script for `bex2_wasm` runs
# this; see build-runtime.sh for the options and outputs.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd -P)"
"$here/build-runtime.sh" --flavor full
"$here/build-runtime.sh" --flavor lite
"$here/build-runtime.sh" --flavor compiler
