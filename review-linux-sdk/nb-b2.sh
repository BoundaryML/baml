#!/bin/bash
# Build + test-check of the scratch merge; prints errors only.
cd "$(dirname "$0")/../baml_language"
std=(-p std_core -p std_env -p std_io -p std_sys -p std_process -p std_fs -p std_net -p std_http -p std_ws -p std_json -p std_time -p std_random -p std_regex -p std_crypto -p std_csv -p std_toml -p std_yaml -p std_glob -p std_archive -p std_sap)
rc=0
echo "== library"; cargo build --keep-going --message-format short -p bex2_boundary --features library > /tmp/nb-b2-$$.txt 2>&1 || rc=1; grep -E 'error' /tmp/nb-b2-$$.txt | sort -u | head -60
echo "== cli+generators+std"; cargo build --keep-going --message-format short -p baml_cli -p sdkgen_go -p sdkgen_rust -p sdkgen_python_pydantic2 -p sdkgen_typescript_shared "${std[@]}" > /tmp/nb-b2-$$.txt 2>&1 || rc=1; grep -E 'error' /tmp/nb-b2-$$.txt | sort -u | head -60
echo "== tests check"; cargo check --keep-going --message-format short --tests -p bex2_scheduler -p bex2_runtime -p bex2_boundary -p baml_tests -p baml_cli -p bex2_abi -p baml_cranelift -p baml_bcu -p baml_compiler2_mir -p baml_mir_linker > /tmp/nb-b2-$$.txt 2>&1 || rc=1; grep -E 'error' /tmp/nb-b2-$$.txt | sort -u | head -60
echo "build rc=$rc"
