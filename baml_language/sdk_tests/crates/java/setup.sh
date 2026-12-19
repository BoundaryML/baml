#!/usr/bin/env bash

set -euo pipefail

cd "$(dirname "$0")"

WORKSPACE_ROOT="$(cd ../../.. && pwd)"

echo "==> sdk_test_codegen java (generate fixture SDKs)"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- java)

export GRADLE_USER_HOME="$WORKSPACE_ROOT/target/gradle-home"
mkdir -p "$GRADLE_USER_HOME"

if command -v gradle >/dev/null 2>&1; then
    GRADLE=(gradle)
elif mise which gradle >/dev/null 2>&1; then
    GRADLE=(mise exec -- gradle)
else
    GRADLE=()
    echo "warning: gradle not found on PATH (or via mise); sdk_test_java tests will fail once un-ignored" >&2
fi

echo "==> cargo build -p bridge_java (native bridge library)"
(cd "$WORKSPACE_ROOT" && cargo build -p bridge_java)

if [[ ${#GRADLE[@]} -gt 0 ]]; then
    echo "==> gradle jar (baml_bridge runtime library)"
    "${GRADLE[@]}" -p "$WORKSPACE_ROOT/sdks/java/baml_bridge" jar
fi

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_JAVA_SETUP=1" >> "$NEXTEST_ENV"
fi
