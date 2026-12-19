#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v clang-format > /dev/null; then
    echo "error: clang-format not found on PATH (brew install clang-format)" >&2
    exit 1
fi

find sdks/cpp/bridge_cpp sdk_tests/crates/cpp \
    \( -name generated -o -name pb \) -prune -o \
    \( -name '*.h' -o -name '*.cc' \) -print0 |
    xargs -0 clang-format -i
