#!/usr/bin/env bash
# Native Go sdk-test setup.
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

go_bin="go"
if command -v mise >/dev/null 2>&1; then
    if mise_go="$(mise which go </dev/null 2>/dev/null)" && [[ -n "$mise_go" ]]; then
        go_bin="$mise_go"
        export PATH="$(dirname "$go_bin"):$PATH"
    fi
fi

for fixture in docstrings_etc function_calls type_shapes unsupported_only native_edges package_edges; do
    # Remove stale legacy `native_sdk` trees if a warm runner cache left them behind.
    rm -rf "$fixture/generated/native_sdk"
done

echo "==> sdk_test_codegen go"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- go)

for fixture in docstrings_etc function_calls type_shapes unsupported_only native_edges package_edges; do
    fixture_dir="$fixture/generated"
    [[ -d "$fixture_dir" ]] || continue
    (cd "$fixture_dir" && env -u GOROOT "$go_bin" mod tidy)
done

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_GO_SETUP=1" >> "$NEXTEST_ENV"
    echo "PATH=$PATH" >> "$NEXTEST_ENV"
fi
