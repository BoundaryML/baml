#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
WORKSPACE_ROOT="$(cd ../.. && pwd)"
HEADER="Sources/CBamlBridge/include/baml_bridge.h"

command -v cbindgen >/dev/null 2>&1 || {
    echo "error: cbindgen not found — install with: cargo install cbindgen" >&2
    exit 1
}

tmp="$(mktemp)"
cbindgen \
    --config "$WORKSPACE_ROOT/crates/bridge_cffi/cbindgen.toml" \
    --crate bridge_cffi \
    --output "$tmp" \
    "$WORKSPACE_ROOT/crates/bridge_cffi"

awk '
    { print }
    /^typedef void \(\*CallbackFn\)/ && !injected {
        print ""
        print "/**"
        print " * Host-callable dispatch: BAML invokes a host closure."
        print " * Mirrors `sys_native::host_dispatch::HostDispatchFn`."
        print " * Complete each dispatched call_id exactly once via `complete_host_call`;"
        print " * never issue a blocking BAML call from inside the callback (deadlock)."
        print " */"
        print "typedef void (*HostDispatchFn)(uint64_t host_value_key, uint32_t call_id, const uint8_t *args, uintptr_t length);"
        print ""
        print "/**"
        print " * Drop-on-last-clone notification fired to the host language."
        print " * Mirrors `bex_resource_types::host_value::HostReleaseFn`."
        print " */"
        print "typedef void (*HostReleaseFn)(uint64_t host_value_key);"
        injected = 1
    }
' "$tmp" > "$HEADER"
rm -f "$tmp"

grep -q "typedef void (\*HostDispatchFn)" "$HEADER" || {
    echo "error: HostDispatchFn typedef injection failed — CallbackFn anchor missing?" >&2
    exit 1
}

echo "wrote $HEADER"
