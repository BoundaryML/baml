#!/usr/bin/env bash

set -euo pipefail

cd "$(dirname "$0")"

WORKSPACE_ROOT="$(cd ../../.. && pwd)"
REPO_ROOT="$(cd "$WORKSPACE_ROOT/.." && pwd)"
BRIDGE_TYPESCRIPT="$WORKSPACE_ROOT/sdks/typescript/bridge_typescript"

echo "==> sdk_test_codegen typescript (generate fixture SDKs)"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- typescript)

export npm_config_store_dir="$WORKSPACE_ROOT/target/pnpm-store"
mkdir -p "$npm_config_store_dir"

echo "==> pnpm install at repo root"
(cd "$REPO_ROOT" && pnpm install)

echo "==> pnpm install in sdks/typescript/bridge_typescript"
(cd "$BRIDGE_TYPESCRIPT" && pnpm install --ignore-workspace --ignore-scripts)

echo "==> pnpm build:debug in sdks/typescript/bridge_typescript"
(cd "$BRIDGE_TYPESCRIPT" && pnpm build:debug)

for fixture_dir in */generated; do
    [[ -d "$fixture_dir" ]] || continue
    echo "==> pnpm install in $fixture_dir"
    (cd "$fixture_dir" && pnpm install --force --ignore-workspace --ignore-scripts)
    (cd "$fixture_dir" && pnpm update @boundaryml/baml-bridge --force --ignore-workspace --ignore-scripts)
done

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_TYPESCRIPT_SETUP=1" >> "$NEXTEST_ENV"
fi
