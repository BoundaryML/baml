#!/usr/bin/env bash
# Host toolchains the native SDK suites need on a Linux machine, in one
# directory outside the repo ($LINUX_SDK, default ~/perfq-scratch/linux-sdk):
#   venv/          Python 3.10 (the Mac's fixture interpreter) with pydantic,
#                  pytest, pytest-asyncio, pytest-timeout and pyright. No cffi,
#                  as on the Mac, so the runtime uses ctypes.
#   node/          node_modules with koffi, vitest, typescript, @types/node,
#                  at the Mac's versions.
#   Go modules of sdks/go/baml_go in the module cache.
# Needs uv, node/npm and go on PATH (the repo's mise.toml provides all three).
set -euo pipefail
D=${LINUX_SDK:-$HOME/perfq-scratch/linux-sdk}
REPO=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$D"
[ -x "$D/venv/bin/python" ] || uv venv -q -p 3.10 "$D/venv"
uv pip install -q -p "$D/venv/bin/python" pydantic==2.14.4 pytest==9.2.0 pytest-asyncio==1.5.0 pytest-timeout pyright==1.1.414 typing_extensions
"$D/venv/bin/python" -c 'import pydantic, pytest, pytest_asyncio, pytest_timeout; print("python ok", pydantic.VERSION)'
mkdir -p "$D/node"
[ -f "$D/node/package.json" ] || echo '{"private":true}' > "$D/node/package.json"
(cd "$D/node" && npm install --silent --no-audit --no-fund koffi@3.4.0 typescript@5.8.3 vitest@3.2.4 @types/node@24.19.4)
node -e "for (const p of ['koffi','typescript','vitest','@types/node']) console.log(p, require('$D/node/node_modules/'+p+'/package.json').version)"
(cd "$REPO/baml_language/sdks/go/baml_go" && go mod download && cd bamllib && go mod download)
echo "go ok: $(go version)"
# pyright fetches its npm package on first use; do it here, not inside a test.
"$D/venv/bin/pyright" --version
