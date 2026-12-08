#!/usr/bin/env bash
set -u
ulimit -c 0
T=${T:-$(mktemp -d)}
cd "$(dirname "$0")/.."
python3 $T/srv.py > $T/srv.port & SRV=$!
sleep 1; export REPRO_URL="http://127.0.0.1:$(head -1 $T/srv.port)/hello"
for i in $(seq 8); do
  out=$(BAML_GC_STRESS=1 RUST_BACKTRACE=1 perl -e 'alarm 300; exec @ARGV' netrepro/fetch200-gc 2>&1); rc=$?
  if [ $rc -eq 134 ]; then echo "rc=$rc run $i"; echo "$out" | grep -E "panicked at|thread '|^  [0-9]+: " | head -30; break; fi
  echo "run $i rc=$rc $(echo "$out" | tail -2 | tr '\n' ' ' | cut -c1-120)"
done
kill $SRV
