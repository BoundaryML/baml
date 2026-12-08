#!/usr/bin/env bash
# Builds the CLI, the std archives and the boundary library, then runs the
# cargo end-to-end tests of the four native SDKs. Run from the repo root.
# usage: e2e.sh [suite...]   suites: unit rust_codegen rust_run go pyts (default: all)
# env: E2E_PYTHON (default venv313), PYTS_FILTER (cargo test filter), LOG_DIR (full pyts log)
set -uo pipefail
ulimit -c 0
D=${LINUX_SDK:-$HOME/perfq-scratch/linux-sdk}
cd "$(dirname "$0")/../baml_language"
B=$PWD
std=(-p std_core -p std_env -p std_io -p std_sys -p std_process -p std_fs -p std_net -p std_http -p std_ws -p std_json -p std_time -p std_random -p std_regex -p std_crypto -p std_csv -p std_toml -p std_yaml -p std_glob -p std_archive -p std_sap)
echo "== build $(date)"
cargo build -q -p baml_cli "${std[@]}" || { echo BUILD-FAILED; exit 1; }
cargo build -q -p bex2_boundary --features library || { echo BUILD-FAILED; exit 1; }
mkdir -p target/linux-sdk && cp target/debug/libbex2_boundary.a target/linux-sdk/
export BAML_BOUNDARY_LIB=$B/target/linux-sdk/libbex2_boundary.a BAML_NATIVE_STD_LIB_DIR=$B/target/debug
export BAML_NATIVE_E2E_PYTHON=${E2E_PYTHON:-$D/venv313/bin/python} BAML_NATIVE_E2E_NODE_MODULES=$D/node/node_modules BAML_NATIVE_E2E_GO=$(command -v go)
export BAML_NATIVE_E2E_TEST_TIMEOUT_SECS=120 BAML_NATIVE_E2E_RUN_TIMEOUT_SECS=900 GOTOOLCHAIN=local
suites=${*:-unit rust_codegen rust_run go pyts}
for s in $suites; do
  echo "== $s $(date)"
  case $s in
    unit) timeout 1200 cargo test -q -p baml_native -p sdkgen_rust -p sdkgen_go 2>&1 | grep -E 'test result|FAILED|panicked|^---- ' ;;
    rust_codegen) timeout 1800 cargo test -p baml_cli --test native_sdk_codegen -- --test-threads=1 --nocapture 2>&1 | tail -60 ;;
    rust_run) timeout 2400 cargo test -p baml_cli --test native_sdk_run -- --test-threads=1 --nocapture 2>&1 | tail -150 ;;
    go) timeout 3000 cargo test -p baml_cli --test native_go_e2e -- --test-threads=1 --nocapture 2>&1 | tail -250 ;;
    pyts) timeout 3000 cargo test -p baml_cli --test native_sdk_e2e -- --test-threads=1 --nocapture ${PYTS_FILTER:-} > ${LOG_DIR:-/tmp}/pyts-$$.log 2>&1; rc=$?; grep -E "^test |passed|failed|^FAILED| FAIL |Tests |test result" ${LOG_DIR:-/tmp}/pyts-$$.log; (exit $rc) ;;
  esac
  echo "[$s exit ${PIPESTATUS[0]}]"
done
echo "== end $(date)"
