#!/usr/bin/env bash

set -euo pipefail

cd "$(dirname "$0")"

WORKSPACE_ROOT="$(cd ../../.. && pwd)"
SDK_PY="$WORKSPACE_ROOT/sdks/python"

echo "==> sdk_test_codegen python_pydantic2 (generate fixture SDKs)"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- python_pydantic2)

export UV_CACHE_DIR="$WORKSPACE_ROOT/target/uv-cache"
mkdir -p "$UV_CACHE_DIR"

uv_bin="uv"
command -v uv >/dev/null 2>&1 || uv_bin="$(mise which uv)"

for fixture_dir in */generated; do
    [[ -d "$fixture_dir" ]] || continue
    echo "==> uv sync in $fixture_dir"
    (cd "$fixture_dir" && "$uv_bin" sync)
done

SDK_PY_VENV="$SDK_PY/.venv"
echo "==> uv sync (dev) in $SDK_PY"
(cd "$SDK_PY" && UV_PROJECT_ENVIRONMENT="$SDK_PY_VENV" "$uv_bin" sync --group dev --no-install-project)
echo "==> maturin develop (shared baml_bridge extension)"
(cd "$SDK_PY" && VIRTUAL_ENV="$SDK_PY_VENV" "$SDK_PY_VENV/bin/maturin" develop)

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_PYTHON_PYDANTIC2_SETUP=1" >> "$NEXTEST_ENV"
fi
