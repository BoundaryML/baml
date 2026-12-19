#!/usr/bin/env bash

set -euo pipefail

cd "$(dirname "$0")"

WORKSPACE_ROOT="$(cd ../../.. && pwd)"

echo "==> sdk_test_codegen rust (generate fixture crates)"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- rust)

echo "==> cargo build -p bridge_cffi (engine cdylib)"
(cd "$WORKSPACE_ROOT" && cargo build -p bridge_cffi)

export CARGO_TARGET_DIR="$WORKSPACE_ROOT/target/sdk-rust-target"
mkdir -p "$CARGO_TARGET_DIR"

for fixture_dir in */generated; do
    [[ -d "$fixture_dir" ]] || continue
    if [[ ! -f "$fixture_dir/Cargo.toml" ]]; then
        echo "==> skipping $fixture_dir (no Cargo.toml — codegen failed?)"
        continue
    fi
    echo "==> cargo test --no-run --all-features in $fixture_dir"
    (cd "$fixture_dir" && cargo test --no-run --manifest-path Cargo.toml --all-features)
done

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_RUST_SETUP=1" >> "$NEXTEST_ENV"
fi
