#!/usr/bin/env bash
# Builds the `charon` that `baml_port_llbc` and its tests need: the revision in
# the workspace's Cargo.toml with the patches in `charon/` applied. Prints the
# path of the binary, for `CHARON`. Needs rustup.
#
# Usage: export CHARON="$(crates/baml_port_llbc/build-charon.sh [DIR])"

set -euo pipefail

crate="$(cd "$(dirname "$0")" && pwd -P)"
workspace="$(cd "$crate/../.." && pwd -P)"
dir="${1:-$workspace/target/charon}"

rev="$(sed -nE 's/^charon = .*rev = "([0-9a-f]{40})".*/\1/p' "$workspace/Cargo.toml")"
if [[ -z "$rev" ]]; then
  echo "no charon revision in $workspace/Cargo.toml" >&2
  exit 1
fi

{
  mkdir -p "$dir/src"
  cd "$dir/src"
  # Without a repository of its own, git would work on the one around it.
  [[ -d .git ]] || git init --quiet
  git fetch --quiet --depth 1 https://github.com/AeneasVerif/charon "$rev"
  git checkout --quiet --force --detach FETCH_HEAD
  git clean --quiet -fd
  git submodule --quiet update --init --recursive --force --depth 1
  git apply --whitespace=nowarn "$crate"/charon/*.patch

  # Named here, so rustup installs neither the other targets nor the components
  # Charon's own tests need.
  toolchain="$(sed -nE 's/^channel = "(.*)"$/\1/p' charon/rust-toolchain)"
  rustup toolchain install "$toolchain" --profile minimal \
    --component rustc-dev --component llvm-tools --component rust-src
  cd charon
  env -u CARGO_BUILD_TARGET -u RUSTFLAGS CARGO_TARGET_DIR="$dir/target" \
    cargo "+$toolchain" build --locked --release --bin charon --bin charon-driver
} >&2

echo "$dir/target/release/charon"
