#!/usr/bin/env bash
# Go fixture suites on the native back end: reduce each fixture to what packs,
# pack it, generate the Go SDK from the whole fixture, run every test on its own
# in each loader. usage: fixtures.sh   env: MODES (default "purego cgo")
set -uo pipefail
ulimit -c 0
H=$(cd "$(dirname "$0")" && pwd)
B=$(cd "$H/../../baml_language" && pwd)
export SP=${SP:-${LINUX_SDK:-$HOME/perfq-scratch/linux-sdk}/work/go}
mkdir -p $SP
(cd $H/prune && GOTOOLCHAIN=local go build -o $SP/prune-bin .) || { echo "prune build failed"; exit 1; }
for f in function_calls type_shapes; do
  rm -rf $SP/proj/$f $SP/proj/$f.try
  timeout 2400 python3 $H/reduce.py $B/sdk_tests/fixtures/$f/baml_src $SP/proj/$f > $SP/reduce-$f.log 2>&1; echo "reduce $f: $(tail -1 $SP/reduce-$f.log)"
  timeout 900 $H/pack.sh $SP/proj/$f $SP/proj/$f/lib.so 2>&1 | grep -v "^warning" || true
done
for m in ${MODES:-purego cgo}; do
  for f in function_calls type_shapes; do
    MODE=$m $H/fx.sh $f > $SP/fx-$f-$m.log 2>&1 || echo "fx $f $m failed: $(tail -3 $SP/fx-$f-$m.log)"
    echo "== $f $m: $($H/fx_each.sh $f $m | tail -1)"
  done
done
