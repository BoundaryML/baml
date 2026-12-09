#!/usr/bin/env bash
# Builds what the skeleton e2e tests need and runs them in every stress mode
# of the runtime. Run from anywhere; submit through perfq (it builds).
#
#   modes: plain | gc (BAML_GC_STRESS=1, program compiled checked) |
#          migrate (BAML_MIGRATE_STRESS=1, 4 workers) | one (1 worker) | all
#   tests/run-skeleton.sh [mode] [test-file] [-- test args]: `test-file`
#   (e.g. library_e2e) runs that test binary only; args after `--` go to it.
set -euo pipefail
mode="${1:-all}"
only="${2:-}"
shift $(( $# > 2 ? 2 : $# ))
[ "${1:-}" = "--" ] && shift
extra_args=("$@")
targets=(--tests)
[ -n "$only" ] && targets=(--test "$only")
root="$(cd "$(dirname "$0")/../../.." && pwd -P)"
cd "$root"
target="${CARGO_TARGET_DIR:-$root/target}"
out="$target/bex2-boundary-skel"
mkdir -p "$out"

std=(-p std_core -p std_env -p std_io -p std_sys -p std_process -p std_fs -p std_net -p std_http
     -p std_ws -p std_json -p std_time -p std_random -p std_regex -p std_crypto -p std_csv
     -p std_toml -p std_yaml -p std_glob -p std_archive -p std_sap)
cargo build -q -p baml_cli "${std[@]}"
# Its own invocation: the boundary archive must not get bex2_runtime's `entry`.
cargo build -q -p bex2_boundary --features library
# `cargo test` below rebuilds this archive without `library`: keep a copy.
cp "$target/debug/libbex2_boundary.a" "$out/libbex2_boundary.a"
cargo test -q -p bex2_boundary "${targets[@]}" --no-run

export BAML_CLI="$target/debug/baml-cli"
export BAML_BOUNDARY_LIB="$out/libbex2_boundary.a"
export BAML_NATIVE_STD_LIB_DIR="$target/debug"

run() {
  echo "==> mode $1"
  shift
  env "$@" cargo test -q -p bex2_boundary "${targets[@]}" -- --test-threads=1 ${extra_args[@]+"${extra_args[@]}"}
}
case "$mode" in
  plain) run plain ;;
  gc) run gc BAML_NATIVE_CHECKED=1 BAML_GC_STRESS=1 ;;
  migrate) run migrate BAML_MIGRATE_STRESS=1 BAML_WORKERS=4 ;;
  one) run one BAML_WORKERS=1 ;;
  all)
    run plain
    run one BAML_WORKERS=1
    run migrate BAML_MIGRATE_STRESS=1 BAML_WORKERS=4
    run gc BAML_NATIVE_CHECKED=1 BAML_GC_STRESS=1
    run gc+migrate BAML_NATIVE_CHECKED=1 BAML_GC_STRESS=1 BAML_MIGRATE_STRESS=1 BAML_WORKERS=4
    ;;
esac
