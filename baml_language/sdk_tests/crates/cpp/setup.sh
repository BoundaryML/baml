#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

WORKSPACE_ROOT="$(cd ../../.. && pwd)"

echo "==> sdk_test_codegen cpp (generate fixture SDKs)"
(cd "$WORKSPACE_ROOT" && cargo run --quiet -p sdk_test_codegen -- cpp)

echo "==> cargo build -p bridge_cffi (dev cdylib for cpp sdk tests)"
(cd "$WORKSPACE_ROOT" && cargo build -p bridge_cffi --no-default-features --features ring-crypto,bundle-http)

PROTOBUF_SRC="$WORKSPACE_ROOT/target/cpp-protobuf-src"
ABSL_SRC="$WORKSPACE_ROOT/target/cpp-absl-src"

clone_pinned() {
    local repo="$1" tag="$2" dest="$3"
    [[ -d "$dest" ]] && return 0
    echo "==> clone pinned $repo@$tag"
    local tmp="$dest.tmp.$$"
    rm -rf "$tmp"
    git clone --quiet --depth 1 --branch "$tag" "$repo" "$tmp"
    mv "$tmp" "$dest" 2> /dev/null || rm -rf "$tmp"
}
clone_pinned https://github.com/protocolbuffers/protobuf.git v31.1 "$PROTOBUF_SRC"
clone_pinned https://github.com/abseil/abseil-cpp.git 20250127.0 "$ABSL_SRC"

for cache in "$WORKSPACE_ROOT"/target/bridge-cpp-smoke/CMakeCache.txt \
    "$WORKSPACE_ROOT"/target/cpp-fixture-builds/*/build/CMakeCache.txt; do
    [[ -f "$cache" ]] || continue
    tree="$(dirname "$cache")"
    configured_at="$(sed -n 's/^CMAKE_CACHEFILE_DIR:INTERNAL=//p' "$cache")"
    if [[ "$(cd "$configured_at" 2> /dev/null && pwd -P)" != "$(cd "$tree" && pwd -P)" ]]; then
        echo "==> discard $tree (configured at $configured_at)"
        rm -rf "$tree"
    fi
done

case "$(uname -s)" in
    Darwin) RUNTIME_LIB="libbridge_cffi.dylib" ;;
    MSYS* | MINGW* | CYGWIN*) RUNTIME_LIB="bridge_cffi.dll" ;;
    *) RUNTIME_LIB="libbridge_cffi.so" ;;
esac
echo "==> run bridge_cpp core consumer smoke"
BAML_BRIDGE_PATH="$WORKSPACE_ROOT/target/debug/$RUNTIME_LIB" \
    "$WORKSPACE_ROOT/sdks/cpp/bridge_cpp/tests/run.sh"

if [[ -n "${NEXTEST_ENV:-}" ]]; then
    echo "SDK_TEST_CPP_SETUP=1" >> "$NEXTEST_ENV"
fi
