#!/usr/bin/env bash
# Python and TypeScript fixture suites on the native back end (the Mac's
# port-phase3-pyts-harness, with Linux paths): generate both SDKs from the whole
# fixture, pack the largest part that compiles, run the fixture's own pytest and
# vitest corpora. usage: fixtures.sh [fixture...]
set -uo pipefail
ulimit -c 0
H=$(cd "$(dirname "$0")" && pwd)
export BAML=$(cd "$H/../../baml_language" && pwd)
D=${LINUX_SDK:-$HOME/perfq-scratch/linux-sdk}
W=${W:-$D/work/pyts}
export CLI=$BAML/target/debug/baml-cli BOUNDARY=$BAML/target/linux-sdk/libbex2_boundary.a STD=$BAML/target/debug
PY=$D/venv/bin/python NM=$D/node/node_modules
export BAML_CLI_ALLOW_DIRECT=1 DEV_BAML_CLI_DISABLE_AGENT_DETECTION=1 DO_NOT_TRACK=1 BAML_TELEMETRY=off
for fx in ${*:-function_calls type_shapes}; do
  echo "== $fx prep $(date)"
  P=$W/$fx/proj; rm -rf $P; mkdir -p $P
  cp -R $BAML/sdk_tests/fixtures/$fx/baml_src $P/baml_src
  cat > $P/baml.toml <<TOML
[package]
name = "$fx"

[generator.py]
output_type = "python/pydantic"
naming_convention = "preserve-case"
output_dir = "py"
backend = "native"

[generator.ts]
output_type = "typescript/node"
naming_convention = "preserve-case"
output_dir = "ts"
backend = "native"
TOML
  "$CLI" generate --project-dir $P > $W/$fx/generate.log 2>&1 || { echo "generate failed"; tail -20 $W/$fx/generate.log; continue; }
  BAML_BOUNDARY_PLAN_OUT=$W/$fx/plan.json timeout 2400 python3 $H/reduce.py $P > $W/$fx/pack.log 2>&1 || { echo "pack failed"; tail -30 $W/$fx/pack.log; continue; }
  echo "$(tail -1 $W/$fx/pack.log); $(wc -c < $P/lib.so) bytes; removed: $(tr '\n' ';' < $P/removed.txt)"

  echo "== $fx python $(date)"
  R=$W/$fx/py_run; rm -rf $R; mkdir -p $R
  cp -R $P/py/baml_sdk $R/
  cp -R $BAML/sdk_tests/crates/python_pydantic2/$fx/customizable/. $R/
  cp -R $H/py_support/. $R/
  printf '[pytest]\npythonpath = .\npython_files = test_*.py\nasyncio_mode = auto\n' > $R/pytest.ini
  rm -f $W/$fx/py_results.jsonl
  (cd $R && FX_RESULTS=$W/$fx/py_results.jsonl BAML_NATIVE_LIBRARY=$P/lib.so PYTHONPATH=$R \
    timeout 900 "$PY" -m pytest -q -p no:cacheprovider -p no:randomly --timeout 120 --timeout-method thread --continue-on-collection-errors > $W/$fx/py_pytest.txt 2>&1; echo "[pytest exit $?]")
  tail -3 $W/$fx/py_pytest.txt
  python3 $H/classify.py $W/$fx/py_results.jsonl | head -3
  mkdir -p $H/../linux-results/pyts && cp $W/$fx/py_results.jsonl $H/../linux-results/pyts/${fx}_python.jsonl

  echo "== $fx typescript $(date)"
  R=$W/$fx/ts_run; rm -rf $R; mkdir -p $R/node
  cp -R $P/ts/baml_sdk $R/node/
  cp -R $BAML/sdk_tests/crates/typescript/$fx/customizable/. $R/node/
  cp $BAML/sdk_tests/codegen/src/templates/test_runtime.ts $R/node/
  cp $H/ts_support/baml_bridge_stub.ts $R/node/
  cp $H/ts_support/_inlinedbaml.ts $R/node/baml_sdk/
  cp $H/ts_support/native_watchdog.setup.ts $R/
  ln -s $NM $R/node_modules
  echo '{"type":"module","private":true}' > $R/package.json
  cat > $R/vitest.config.ts <<CFG
import { defineConfig } from "vitest/config";
import { fileURLToPath } from "node:url";
export default defineConfig({
  resolve: { alias: { "@boundaryml/baml-bridge": fileURLToPath(new URL("./node/baml_bridge_stub.ts", import.meta.url)) } },
  test: { env: { BAML_TEST_RUNTIME: "node" }, environment: "node", include: ["node/**/*.test.ts"], setupFiles: ["./native_watchdog.setup.ts"] },
});
CFG
  (cd $R && BAML_NATIVE_LIBRARY=$P/lib.so timeout 900 node node_modules/vitest/vitest.mjs run \
    --reporter=json --outputFile=$W/$fx/ts_vitest.json --reporter=default > $W/$fx/ts_vitest.txt 2>&1; echo "[vitest exit $?]")
  python3 $H/vitest_to_jsonl.py $W/$fx/ts_vitest.json > $W/$fx/ts_results.jsonl
  grep -E "Test Files|Tests " $W/$fx/ts_vitest.txt | tail -2
  python3 $H/classify.py $W/$fx/ts_results.jsonl | head -3
  cp $W/$fx/ts_results.jsonl $H/../linux-results/pyts/${fx}_typescript.jsonl
done
