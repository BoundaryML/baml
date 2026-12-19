#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

WORKSPACE_ROOT="$(cd ../../.. && pwd)"

echo "==> sdk_test_codegen swift (generate fixture packages)"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- swift)

echo "==> build-xcframework.sh --host-only (bridge_swift staticlib)"
"$WORKSPACE_ROOT/sdks/swift/scripts/build-xcframework.sh" --host-only

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_SWIFT_SETUP=1" >> "$NEXTEST_ENV"
fi
