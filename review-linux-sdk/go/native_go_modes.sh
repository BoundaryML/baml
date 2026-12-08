#!/usr/bin/env bash
# The native_go fixture per test in four modes (purego, cgo, race, race+cgo),
# and bamllib's own tests in the same four, on the module the last
# `cargo test --test native_go_e2e` laid out. Run after e2e.sh go.
set -uo pipefail
ulimit -c 0
B=$(cd "$(dirname "$0")/../../baml_language" && pwd)
export GOFLAGS=-mod=mod GOTOOLCHAIN=local
d=$(ls -td $B/target/tmp/native_go_e2e/*/ | head -1); mod=$d/module; lib=$(ls $d/libnative_go.so)
echo "module $mod"
O=${LINUX_SDK:-$HOME/perfq-scratch/linux-sdk}/work/native_go; rm -rf $O; mkdir -p $O
for m in purego cgo race race_cgo; do
  case $m in purego) a="";; cgo) a="-tags bamllib_cgo";; race) a="-race";; race_cgo) a="-race -tags bamllib_cgo";; esac
  (cd $mod && go test $a -c -o $O/$m.test .) || { echo "$m: build failed"; continue; }
  p=0; f=0; s=0; fl=""
  for t in $($O/$m.test -test.list '.*'); do
    (cd $mod && BAML_LIBRARY=$lib timeout 300 $O/$m.test -test.run "^$t\$" -test.v -test.count 1 -test.timeout 240s > $O/$m-$t.txt 2>&1); rc=$?
    if grep -q "^--- SKIP: $t " $O/$m-$t.txt; then s=$((s+1)); elif [ $rc = 0 ]; then p=$((p+1)); else f=$((f+1)); fl="$fl $t(rc=$rc)"; fi
  done
  echo "native_go $m per test: pass $p skip $s fail $f${fl:+ ->$fl}"
  (cd $mod && BAML_LIBRARY=$lib timeout 900 go test $a -count=1 -timeout 600s . > $O/$m-whole.txt 2>&1); echo "native_go $m whole suite: exit $? $(grep -o 'host functions [0-9]*, host values [0-9]*, handles [0-9]*' $O/$m-whole.txt | tail -1)"
  (cd $B/sdks/go/baml_go/bamllib && timeout 900 go test $a -count=1 ./... > $O/$m-bamllib.txt 2>&1); echo "bamllib $m: exit $? $(grep -cE '^(ok|FAIL)' $O/$m-bamllib.txt) packages, $(grep -c '^FAIL' $O/$m-bamllib.txt) failing"
done
