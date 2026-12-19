#!/bin/bash

set -x
set -e

export LC_ALL=C
export LANG=C

cd ..

echo "Installing system dependencies..."
dnf install -y gcc make readline-devel zlib-devel openssl-devel libyaml-devel
dnf install -y llvm clang
dnf install -y git wget tar gzip bzip2 xz

if ! command -v curl &> /dev/null; then
    echo "Error: curl is not available"
    exit 1
fi

echo "Installing Rust..."
if ! command -v rustc &> /dev/null; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable
    source "$HOME/.cargo/env"
fi
export PATH="$HOME/.cargo/bin:$PATH"

rustup default stable
rustup target add wasm32-unknown-unknown

echo "Installing wasm-pack..."
cargo install wasm-pack --version 0.14.0 || true

echo "Rust version: $(rustc --version)"
echo "Node version: $(node --version)"
echo "pnpm version: $(pnpm --version)"
echo "wasm-pack version: $(wasm-pack --version)"

export OPENSSL_NO_VENDOR=1

echo "Installing pnpm workspace..."
pnpm install --frozen-lockfile --prod=false

echo "Generating proto types..."
pnpm --filter @b/pkg-proto run generate

echo "Building bridge_wasm..."
if [[ -n "${VERCEL_GIT_COMMIT_SHA:-}" ]]; then
    export BAML_GIT_SHA="$VERCEL_GIT_COMMIT_SHA"
fi
pnpm --filter @b/pkg-playground run build:wasm

echo "Building app-promptfiddle..."
pnpm --filter app-promptfiddle run build

ls -l app-promptfiddle/.next-build || true
