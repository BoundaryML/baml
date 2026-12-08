#!/usr/bin/env bash
# The CLI, the std archives and the boundary library (library feature, copied
# aside to target/linux-sdk), as the suites expect them. Run from anywhere.
set -euo pipefail
cd "$(dirname "$0")/../baml_language"
std=(-p std_core -p std_env -p std_io -p std_sys -p std_process -p std_fs -p std_net -p std_http -p std_ws -p std_json -p std_time -p std_random -p std_regex -p std_crypto -p std_csv -p std_toml -p std_yaml -p std_glob -p std_archive -p std_sap)
cargo build -q -p baml_cli "${std[@]}"
cargo build -q -p bex2_boundary --features library
mkdir -p target/linux-sdk && cp target/debug/libbex2_boundary.a target/linux-sdk/
