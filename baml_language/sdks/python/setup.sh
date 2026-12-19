#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

_slow_build_hint() {
    sleep 15
    echo "  (still building — first run compiles the Rust extension, subsequent runs are fast)"
}
_slow_build_hint &
HINT_PID=$!

echo "==> uv sync"
uv sync

kill $HINT_PID 2>/dev/null || true
wait $HINT_PID 2>/dev/null || true

echo "==> Setup complete"
