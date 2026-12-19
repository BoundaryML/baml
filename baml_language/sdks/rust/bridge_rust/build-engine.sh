#!/usr/bin/env bash

set -euo pipefail

cd "$(dirname "$0")/../../.."

echo "==> cargo build -p bridge_cffi (engine cdylib for baml_bridge tests)"
cargo build -p bridge_cffi
