# gcbench

`gcbench` measures what the BEX VM garbage collector costs BAML programs — in CPU
time, peak memory, collection counts, and pause times — and how those numbers
move when you change collector settings (`BAML_GC_GROWTH`, `BAML_GC_MIN_GROWTH`)
or compare two builds.

Compared to `tools/speedtest`, `gcbench` is built specifically for collector
experiments:

- sweeps an environment variable and reports one row per value relative to a
  baseline;
- verifies the output of every run before and during timing;
- interleaves rounds with rotating row order so host drift affects rows evenly;
- probes collection counts and pause distributions from `baml.gc` telemetry
  spans.

Requirements: Python 3.11+ (standard library only). Runs on macOS and Linux.

> **Current CLI compatibility note:** `gcbench.py` (`pack_project_toml` and
> `build_vm`) still generates `[pack.env_var_names]` in `baml.toml` and invokes
> `baml-cli pack ... --host-binary`. In the current `baml_cli`, `pack` has been
> replaced by `baml build --vm` and `[pack]` has been replaced by `[build]` /
> `[telemetry.build]` (with GC settings under `[build.gc]`). Until `gcbench.py`
> is updated to emit `[telemetry.build.env_var_names]` and invoke `baml-cli
> build --vm`, building workloads against a current `baml-cli` will fail.

## Quick start

From `baml_language/`:

```sh
cargo build --release -p baml_cli -p baml_pack_host
python3 tools/gcbench/gcbench.py build           # build, verify, and run GC probe (untimed)
python3 tools/gcbench/gcbench.py run --rounds 5  # measure and print summary tables
```

`run` writes `results.json` and `summary.md` to
`tools/gcbench/results/<timestamp>/` (override with `--out`). Reprint tables
from any saved run with:

```sh
python3 tools/gcbench/gcbench.py summary tools/gcbench/results/<timestamp>/results.json
```

Compiled workloads and verification/probe markers are cached under
`~/.cache/baml-gcbench` (override with `--cache` or `GCBENCH_CACHE`).

The default config, `variants.toml`, compares the default VM settings (baseline
`vm`: `growth = 4`, `min_growth = 8MiB`) against:

- `vm-growth`: sweeps `BAML_GC_GROWTH` over `1.5`, `2`, `4`, `8`
- `vm-min-growth`: sweeps `BAML_GC_MIN_GROWTH` over `2MiB`, `8MiB`, `32MiB`
- `vm-tight`: sets `BAML_GC_GROWTH=2` and `BAML_GC_MIN_GROWTH=2MiB`

Filter what runs with:

- `--variants growth` — comma-separated variant labels or `[groups]` names (the
  baseline and any `relative_to` reference are always included automatically)
- `--values 2,4` — subset of sweep values
- `--workloads live-heap,splay-2k` — comma-separated workload IDs, short names,
  or `all`
- `--iters N` — override steady-state iteration count for all selected workloads
- `--timeout SECONDS` — per-run timeout (default `600`)

## Configuration & comparing two builds

To compare another checkout's build against the current one, build `baml_cli`
and `baml_pack_host` in both checkouts and run `configs/compare-builds.toml`:

```sh
GCBENCH_BASE=../other-checkout/baml_language \
  python3 tools/gcbench/gcbench.py run --config tools/gcbench/configs/compare-builds.toml
```

### Config keys

Top-level keys in a config TOML file (see `variants.toml` and
`configs/compare-builds.toml`):

- `baseline` (default `"vm"`): label of the non-swept reference variant.
- `iters` (default `20`): default steady-state iteration count `N`.
- `[iters_override]`: map of `"<workload-id>" = N` overrides.
- `workloads`: list of workload IDs (resolved from `tools/speedtest/workloads/`
  first, falling back to `tools/gcbench/workloads/`).
- `[groups]`: named lists of variant labels for `--variants`.
- `[[variant]]`: list of variant definitions.

Keys inside each `[[variant]]` table:

- `label` (required): unique variant name.
- `baml_cli` (default `"target/release/baml-cli"`): path to `baml-cli`. Relative
  paths resolve against `baml_language/`; `${VAR}` and `~` are expanded.
- `pack_host` (optional): path to `baml-pack-host` (defaults to
  `baml-pack-host` alongside `baml_cli`).
- `pack_toml` (optional): extra TOML appended to the generated `baml.toml` at
  build time (for example `"[build.gc]\ngrowth = 2"` for current `baml_cli`, or
  `"[pack.gc]\ngrowth = 2"` for pre-rename builds).
- `env` (optional): table of environment variables set for this variant.
- `sweep` (optional): `{ var = "ENV_NAME", values = [...] }` — expands the
  variant into one row per value (`<label>@<value>`).
- `relative_to` (optional): non-swept variant label used as the ratio
  denominator in this variant's sweep tables (defaults to `baseline`).

## What a run does

Each workload is wrapped in a generated `gcbench_entry()` function and built
twice per variant: once with `N = 1` (**cold**) and once with `N` iterations
(**steady**, from `iters_override` or `iters`). Every iteration's result is
folded into an accumulator so calls cannot be optimized away, and the binary
prints `<first_result> <accumulator>`.

- **Verification.** Before timing, each built program runs once per row. The
  first result must match `expect` in the workload's `bench.toml`, and all rows
  must agree on the accumulator. Failing rows are dropped from that workload and
  reported loudly. Every timed run is checked again; if any run crashes or
  returns a wrong result, `run` still writes `results.json` and `summary.md` and
  exits with status `4`.
- **Rounds.** In each round, every workload runs every row (cold then steady),
  rotating the row order across rounds. Tables report the best round and, in
  brackets, the median.
- **Steady vs. cold.** Steady cost per iteration is `(cost(N) - cost(1)) / (N - 1)`.
  Cold is the 1-iteration program (process startup, optional `setup()`, and one
  call).
- **GC probe.** During `build` (and `run`'s prepare phase), each executable runs
  once more untimed with telemetry enabled (`BAML_TELEMETRY=low` unless the
  variant already sets a non-off level). The harness queries recorded `baml.gc`
  spans via `baml-cli local recordings query`, dropping shutdown collections
  (`trigger == "shutdown"`). Pass `--no-gc-probe` to skip.
- **Environment isolation.** Inherited `BAML_GC_*`, `BAML_TELEMETRY`,
  `BAML_HOME`, `MALLOC_*`, `GLIBC_TUNABLES`, and all swept variables are
  stripped before applying variant settings. Every trial gets a fresh, empty
  `BAML_HOME`.

## Reading the tables

- **Per workload:** steady and cold CPU (best and median), steady wall ms/iter,
  peak MiB of the N-iteration run, cold page faults, GCs/iter, GCs cold, max and
  p99 pause ms, pause share %, and failure counts.
- **Per swept variable:** two ratio tables (steady CPU and peak memory) showing
  geometric mean over workloads with data and each workload relative to
  `baseline` (or `relative_to`). Values below `1.000` are lower/better.
- **Geometric mean:** every row relative to `baseline` across steady CPU, cold
  CPU, and peak memory.

The summary header records machine specs, each binary's path, SHA-256, and
checkout commit (at run time), round durations, and outside CPU load per round
(flagging noisy rounds).

## Platform metrics

- **macOS:** CPU is elapsed cycles (`Mcyc`) and peak memory is peak memory
  footprint, parsed from `/usr/bin/time -l`. `results.json` also stores
  `max_rss_bytes` for comparison with Linux.
- **Linux:** CPU is user + system CPU time (`CPU ms`) and peak memory is
  `ru_maxrss`, collected via `os.wait4`.

Do not compare absolute numbers across operating systems; compare ratios.

## Keeping noise down

- **Busy-machine gate.** Before timing, `run` measures busy cores. If outside
  load exceeds `--max-busy` (default `1.0`), it waits up to `--wait-idle`
  (default `120` s) and then exits with status `3`. Pass `--force` to measure
  anyway (with a warning).
- **Job queues.** Set `GCBENCH_QUEUED=1` when invoked from a serialized job
  queue: `gcbench` waits at most 30 s and then proceeds with a warning.
- **Rounds.** Use at least 5 rounds; small-heap peak memory can vary by a few
  percent across runs.
- **Noise floor.** Keep a repeat row identical to the baseline (such as
  `vm-growth@4` in `variants.toml` or `base-again` in
  `configs/compare-builds.toml`); its distance from `1.000` shows measurement
  noise.
- **Calibrating iteration counts.** Run `gcbench.py calibrate --target 1.0`
  (default target `0.5` s) to print an `[iters_override]` block targeting a
  fixed steady wall time per workload. Keep iteration counts constant across
  runs you compare.

## Memory over time and runtime floor

On Linux, `memtrace` runs the baseline's N-iteration executable and polls
`VmRSS` from `/proc/<pid>/status` every 10 ms (`--interval`, default `0.01`) to
see whether RSS drops after collections. `--env-sets` tests multiple
environments (for example glibc malloc tunables):

```sh
python3 tools/gcbench/gcbench.py memtrace --workloads live-heap,splay-2k \
  --env-sets 'plain=;mmap-threshold=MALLOC_MMAP_THRESHOLD_=131072'
```

It writes `memtrace.json` and `memtrace.md` under
`tools/gcbench/results/memtrace-<timestamp>/`.

`--workloads baseline/empty` runs the minimal no-allocation workload in
`tools/gcbench/workloads/baseline/empty/` to measure the runtime's baseline
memory floor.

## Self-test

`selftest/vm-sweep.toml` sweeps `GCBENCH_STANDIN`, which the VM ignores; every
row should measure near `1.000x`:

```sh
python3 tools/gcbench/gcbench.py run --config tools/gcbench/selftest/vm-sweep.toml --rounds 2
```
