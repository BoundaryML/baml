#!/usr/bin/env bash
set -euo pipefail

# Bash reads script files incrementally. Running pnpm install from this script can
# mutate the mounted workspace in CI/Docker, so execute from a temp copy first.
if [[ "${VERCEL_BUILD_SCRIPT_FROM_TMP:-}" != "1" ]]; then
  export VERCEL_BUILD_SCRIPT_DIR
  VERCEL_BUILD_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

  tmp_script="$(mktemp "${TMPDIR:-/tmp}/vercel-build.XXXXXX.sh")"
  cp "${BASH_SOURCE[0]}" "$tmp_script"
  chmod +x "$tmp_script"

  export VERCEL_BUILD_SCRIPT_FROM_TMP=1
  exec bash "$tmp_script" "$@"
fi
trap 'rm -f "${BASH_SOURCE[0]}"' EXIT

# Belt-and-suspenders for non-interactive CI. Most tools auto-detect "no TTY"
# and act non-interactively, but a few (notably corepack) prompt anyway.
exec </dev/null                              # any read() of stdin gets EOF immediately
export CI=1                                  # most tools switch to non-interactive
export COREPACK_ENABLE_DOWNLOAD_PROMPT=0     # corepack-specific override
export DEBIAN_FRONTEND=noninteractive        # in case anything shells out to apt
export NEXT_TELEMETRY_DISABLED=1
export NODE_OPTIONS="${NODE_OPTIONS:-} --max-old-space-size=6144"

# Vercel runs this from typescript2/app-website/ (the project Root Directory).
cd "${VERCEL_BUILD_SCRIPT_DIR}/.."

echo "==> [1/3] Ensure pnpm is on PATH"
if ! command -v pnpm >/dev/null 2>&1; then
  corepack enable pnpm || npm install -g pnpm
fi

echo "==> [2/3] Install JS deps from the monorepo root (workspace:* deps need workspace context)"
( cd ../ && pnpm install --frozen-lockfile --prod=false )

echo "==> [3/3] Build Next site"
pnpm build
