#!/usr/bin/env bash
# Native Rust sdk-test setup.
set -euo pipefail

cd "$(dirname "$0")"
WORKSPACE_ROOT="$(cd ../../.. && pwd)"

if [[ "${BAML_RUNTIME_LIB_PREBUILT:-}" != "1" ]] && [[ -z "${BAML_BOUNDARY_LIB:-}" ]]; then
    echo "==> building baml-cli, bex2_boundary (library), and std_* staticlibs"
    (cd "$WORKSPACE_ROOT" && cargo build -p baml_cli --bin baml-cli \
        -p std_core -p std_env -p std_io -p std_sys -p std_process \
        -p std_fs -p std_net -p std_http -p std_ws -p std_json \
        -p std_time -p std_random -p std_regex -p std_crypto -p std_csv \
        -p std_toml -p std_url -p std_yaml -p std_glob -p std_archive -p std_sap)
    (cd "$WORKSPACE_ROOT" && cargo build -p bex2_boundary --features library)
fi

echo "==> sdk_test_codegen rust"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- rust)

export CARGO_TARGET_DIR="$WORKSPACE_ROOT/target/sdk-rust-target"
mkdir -p "$CARGO_TARGET_DIR"

for fixture in docstrings_etc function_calls type_shapes unsupported_only; do
    fixture_dir="$fixture/generated"
    [[ -d "$fixture_dir" ]] || continue
    if [[ ! -f "$fixture_dir/Cargo.toml" ]]; then
        echo "==> skipping $fixture_dir (no Cargo.toml)"
        continue
    fi
    echo "==> cargo test --no-run --all-features in $fixture_dir"
    (cd "$fixture_dir" && cargo test --no-run --manifest-path Cargo.toml --all-features)
done

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_RUST_SETUP=1" >> "$NEXTEST_ENV"
fi
