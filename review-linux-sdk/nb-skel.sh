#!/bin/bash
# The library's suites in the five modes, each test binary on its own with a
# time limit, so a failure or a hang does not stop the rest.
set -u
ulimit -c 0
timeout() { perl -e '$t=shift; $p=fork; if(!$p){setpgrp(0,0); exec @ARGV} $SIG{ALRM}=sub{kill "KILL",-$p; print "TIMEOUT\n"; exit 124}; alarm $t; waitpid $p,0; exit($?>>8)' "$@"; }
H=$(cd "$(dirname "$0")" && pwd)
cd "$H/../baml_language"
R=$PWD
TD=${CARGO_TARGET_DIR:-$R/target}
O=$H/out/skel-$(uname -s)${GATE_TAG:-}; rm -rf $O; mkdir -p $O
crates/bex2_boundary/tests/run-skeleton.sh plain codec_e2e -- --list > $O/build.txt 2>&1 || { echo "build failed"; tail -20 $O/build.txt; exit 1; }
export BAML_CLI="$TD/debug/baml-cli" BAML_BOUNDARY_LIB="$TD/bex2-boundary-skel/libbex2_boundary.a" BAML_NATIVE_STD_LIB_DIR="$TD/debug"
bins=$(ls crates/bex2_boundary/tests/*.rs | xargs -n1 basename | sed 's/\.rs$//')
for m in plain one migrate gc gc+migrate; do
  case $m in plain) e="X=1";; one) e="BAML_WORKERS=1";; migrate) e="BAML_MIGRATE_STRESS=1 BAML_WORKERS=4";; gc) e="BAML_NATIVE_CHECKED=1 BAML_GC_STRESS=1";; gc+migrate) e="BAML_NATIVE_CHECKED=1 BAML_GC_STRESS=1 BAML_MIGRATE_STRESS=1 BAML_WORKERS=4";; esac
  for b in $bins; do
    f=$O/$m-$b.txt
    timeout ${PER_BIN:-900} env $e cargo test -p bex2_boundary --test $b -- --test-threads=1 > $f 2>&1; rc=$?
    res=$(grep -E '^test result' $f | tail -1 | sed -E 's/test result: //; s/; [0-9]+ ignored.*//')
    fails=$(grep -E '^test .* FAILED$' $f | sed -E 's/^test (.*) \.\.\. FAILED/\1/' | tr '\n' ' ')
    hung=""; [ $rc = 124 ] && hung="HUNG in: $(grep -E '^test ' $f | tail -1)"
    echo "$m $b rc=$rc ${res:-no result} ${fails:+FAILED: $fails}$hung"
  done
done
