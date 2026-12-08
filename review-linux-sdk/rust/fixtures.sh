#!/bin/sh
# Rust fixture suites on the native back end (the Mac's whole/run.sh, stack2
# mode): SDK from the whole fixture, library from the Mac's stack2 reduction in
# fixtures/<fx>_stack2, per-test gating; then compare.py against the Mac's run.
ulimit -c 0
H=$(cd "$(dirname "$0")" && pwd)
B=$(cd "$H/../../baml_language" && pwd)
OUT=${OUT:-${LINUX_SDK:-$HOME/perfq-scratch/linux-sdk}/work/rust}
export BAML_BOUNDARY_LIB=$B/target/linux-sdk/libbex2_boundary.a BAML_NATIVE_STD_LIB_DIR=$B/target/debug
mkdir -p $OUT $H/../linux-results/rust
for fx in function_calls type_shapes; do
  P=$H/fixtures/${fx}_stack2
  W=$OUT/$fx; rm -rf $W; mkdir -p $W
  E2E_FULL=1 timeout 2400 python3 -I $H/e2e.py $fx $P $W $P > $W.out 2>&1
  echo "[$fx exit $?]"; tail -5 $W.out
  python3 -I $H/compare.py $H/../mac-results/rust/$fx $W
  cp $W/summary.json $H/../linux-results/rust/$fx.summary.json; cp $W/test.log $H/../linux-results/rust/$fx.test.log
done
