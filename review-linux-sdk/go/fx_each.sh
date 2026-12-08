#!/usr/bin/env bash
# Per-test run of a staged and pruned fixture module (after fx.sh). usage: fx_each.sh <fixture> <purego|cgo>
set -uo pipefail
export GOTOOLCHAIN=local GOFLAGS=-mod=mod
f=$1; m=$2; mod=$SP/e2e/$f; out=$SP/results/$m/each-$f; rm -rf $out; mkdir -p $out
a=""; [ $m = cgo ] && a="-tags bamllib_cgo"
cd $mod && go test $a -c -o $out/t.test . || exit 1
for t in $($out/t.test -test.list '.*'); do
  BAML_LIBRARY=$SP/proj/$f/lib.so timeout 180 $out/t.test -test.run "^$t\$" -test.v -test.timeout 120s > $out/$t.txt 2>&1
  rc=$?; [ $rc = 0 ] && r=PASS || r="FAIL($rc)"
  echo "$t $r" >> $out/summary.txt
done
echo "pass $(grep -c PASS $out/summary.txt) fail $(grep -vc PASS $out/summary.txt) notcompiled $(grep -c '	Test' $SP/results/$m/$f-pruned.tsv)"
