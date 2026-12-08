#!/usr/bin/env bash
# Pack each probe natively (fasttest runtime) and run it; then the coverage count.
set -u
ulimit -c 0
P=$(cd "$(dirname "$0")" && pwd)
R=$(cd "$P/../../baml_language" && pwd)
CLI=$R/${CARGO_TARGET_DIR:-target}/debug/baml-cli
export BAML_CLI_ALLOW_DIRECT=1 DEV_BAML_CLI_DISABLE_AGENT_DETECTION=1 DO_NOT_TRACK=1 BAML_TELEMETRY=off
W=${W:-/tmp/nb-probes-$$}; mkdir -p $W
for f in panics jsonmissing kwcb fallback throwst; do
  echo "===== $f"
  rm -rf $W/$f; mkdir -p $W/$f; cp $P/$f.baml $W/$f/main.baml
  ( cd $W/$f && timeout 300 $CLI pack --agent-skill-check off --native --file main.baml --runtime-lib $R/${CARGO_TARGET_DIR:-target}/fasttest/libbex2_runtime.a --std-lib-dir $R/${CARGO_TARGET_DIR:-target}/fasttest -o prog main_test 2>&1 | grep -vE '^\s*$' | tail -8 )
  if [ -x $W/$f/prog ]; then echo "-- run"; timeout 60 $W/$f/prog 2>&1 | tail -6; echo "exit ${PIPESTATUS[0]}"; fi
done
echo "===== coverage"
mkdir -p $W/cov/baml_src; cp $P/panics.baml $W/cov/baml_src/main.baml; printf '[package]\nname = "cov"\n' > $W/cov/baml.toml
( cd $W/cov && BAML_BOUNDARY_EXPORT_PACKAGES=all BAML_BOUNDARY_PLAN_OUT=$W/cov/plan.json timeout 900 $CLI pack --agent-skill-check off --native --shared --project-dir . -o lib.so --boundary-lib $R/${CARGO_TARGET_DIR:-target}/bex2-boundary-skel/libbex2_boundary.a --std-lib-dir $R/${CARGO_TARGET_DIR:-target}/debug 2>&1 | tail -3 )
python3 - "$W/cov/plan.json" <<'PY'
import json, sys, collections
try: p = json.load(open(sys.argv[1]))
except Exception as e: print("no plan:", e); sys.exit()
c = p.get("coverage", {})
names = c.get("unimplemented_names", [])
print({k: v for k, v in c.items() if k != "unimplemented_names"})
print("unimplemented", len(names), dict(collections.Counter(n.split(".")[0] for n in names)))
for n in names: print("  ", n)
PY
