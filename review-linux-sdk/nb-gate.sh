#!/bin/bash
# Test gate of the scratch merge: build, scheduler tests, runtime archives in
# debug + fasttest, cranelift_e2e, the library's five modes, the probes.
# usage: nb-gate.sh [sections...]  (default: build sched libs e2e skel probes)
set -u
ulimit -c 0
# macOS has no `timeout`: kill the process group after $1 seconds.
timeout() { perl -e '$t=shift; $p=fork; if(!$p){setpgrp(0,0); exec @ARGV} $SIG{ALRM}=sub{kill "KILL",-$p; print STDERR "TIMEOUT\n"; exit 124}; alarm $t; waitpid $p,0; exit($?>>8)' "$@"; }
export -f timeout 2>/dev/null || true
H=$(cd "$(dirname "$0")" && pwd)
cd "$H/../baml_language"
O=$H/out/gate-$(uname -s)${GATE_TAG:-}; mkdir -p $O
TD=${CARGO_TARGET_DIR:-target}
std=(-p std_core -p std_env -p std_io -p std_sys -p std_process -p std_fs -p std_net -p std_http -p std_ws -p std_json -p std_time -p std_random -p std_regex -p std_crypto -p std_csv -p std_toml -p std_yaml -p std_glob -p std_archive -p std_sap)
for s in ${*:-build sched libs e2e skel probes repro}; do
  echo "===== $s $(date +%T)"
  case $s in
    build) cargo build -q -p baml_cli -p bex2_boundary -p sdkgen_go -p sdkgen_rust -p sdkgen_python_pydantic2 -p sdkgen_typescript_shared "${std[@]}" > $O/build.txt 2>&1; echo "exit $?"; grep -E '^error' $O/build.txt | head ;;
    sched) timeout 2400 cargo nextest run -p bex2_scheduler --no-fail-fast > $O/sched.txt 2>&1; echo "exit $?"; grep -E '^\s+(FAIL|SIGSEGV|SIGABRT|SIGBUS|TIMEOUT|LEAK)|Summary|^error' $O/sched.txt | sort -u | tail -30 ;;
    libs) for p in debug fasttest; do a=(); [ $p = fasttest ] && a=(--profile fasttest); cargo build -q ${a[@]+"${a[@]}"} -p bex2_runtime "${std[@]}" --features bex2_runtime/entry,bex2_runtime/checks > $O/libs-$p.txt 2>&1; echo "$p exit $?"; done ;;
    e2e) BAML_RUNTIME_LIB_PREBUILT=1 timeout 3600 cargo nextest run --cargo-profile fasttest -p baml_tests --test cranelift_e2e --no-fail-fast > $O/e2e.txt 2>&1; echo "exit $?"; grep -E '^\s+(FAIL|SIGSEGV|SIGABRT|SIGBUS|TIMEOUT)|Summary|^error' $O/e2e.txt | sort -u | tail -40 ;;
    skel) timeout 5400 crates/bex2_boundary/tests/run-skeleton.sh all > $O/skel.txt 2>&1; echo "exit $?"; grep -E '^==> mode|test result|FAILED|panicked|^error|SIGSEGV|signal' $O/skel.txt | head -60 ;;
    probes) W=$O/probes timeout 1800 $H/nb-probes/run.sh > $O/probes.txt 2>&1; echo "exit $?"; cat $O/probes.txt | grep -v '^   ' | head -80; grep -c '^   ' $O/probes.txt ;;
    repro) export T=$(mktemp -d); timeout 3000 ./netrepro/run.sh > $O/repro.txt 2>&1; echo "exit $?"; grep -E '^(plain|gc) run' $O/repro.txt; if grep -qE '^gc run .*rc=(134|1[0-9][0-9])' $O/repro.txt; then timeout 2700 ./netrepro/first-panic.sh > $O/repro-first.txt 2>&1; head -40 $O/repro-first.txt; fi ;;
  esac
done
echo "===== end $(date +%T)"
