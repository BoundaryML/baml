#!/usr/bin/env bash
set -euo pipefail

# Install the CLI version that matches the workspace's wasm-bindgen dependency.
# cargo install --locked wasm-bindgen-cli --version 0.2.122
docs_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$docs_dir/../../.."
target_dir="${CARGO_TARGET_DIR:-target}"
cargo build --locked --release --target wasm32-unknown-unknown \
    --target-dir "$target_dir" -p baml_test_impact --example impact_wasm
wasm-bindgen "$target_dir/wasm32-unknown-unknown/release/examples/impact_wasm.wasm" \
    --target web --out-dir "$docs_dir" --out-name impact_wasm --no-typescript
