# stdlib-matrix

Maps TypeScript's standard library (ECMAScript globals, Web APIs, and Node
built-in modules) onto BAML's standard library — answering for each TypeScript
symbol what a BAML developer would use instead, whether BAML makes it
unnecessary, or whether nothing in BAML covers it. The audience is someone who
knows TypeScript and does not yet know BAML, so questions are asked in that
direction and the report is keyed by TypeScript symbol.

The tool is itself a BAML package (`baml.toml` and `baml_src/`).
`tools/stdlib-matrix/run` extracts both surfaces into `data/`, runs the BAML
program via `baml-cli`, and writes the report artifacts.

## Prerequisites & usage

Running locally requires:

- `baml-cli` built at `baml_language/target/debug/baml-cli` (or set `BAML_BIN`):
  ```sh
  cargo build --manifest-path baml_language/Cargo.toml -p baml_cli --bin baml-cli
  ```
- `jq` to decode BAML JSON output
- `node` to run `extractors/ts-surface.mjs` (not needed with `--skip-extract`)

Common invocations from the repository root:

```sh
tools/stdlib-matrix/run                                                             # extract both surfaces, no judgements, no cost
tools/stdlib-matrix/run --llm                                                       # judge everything
tools/stdlib-matrix/run --llm --previous tools/stdlib-matrix/report/matrix.json     # only re-judge what moved
tools/stdlib-matrix/run --llm --only Date                                           # one container, for proving a change
tools/stdlib-matrix/run --llm --concurrency 16                                      # override default concurrency (8)
tools/stdlib-matrix/run --help                                                      # every flag
```

Without `--llm`, the run extracts both surfaces and concludes nothing: every
TypeScript symbol comes out unjudged. Nothing pairs the two sides
deterministically by name similarity.

`--llm` requires `OPENAI_API_KEY` in the environment (locally,
`infisical run -- tools/stdlib-matrix/run --llm`).

To verify credentials and model access before spending a run on them — or before
configuring CI — `check_client` makes a single trial call through `Aligner`
(`openai.ResponsesClient` wrapped in `ai.clients.Retry` in `baml_src/align.baml`):

```sh
baml_language/target/debug/baml-cli run --project-dir tools/stdlib-matrix check_client
```

(Or `cd tools/stdlib-matrix && baml run check_client` if `baml` is on `PATH`.)
If the client rejects the call, `check_client` surfaces the underlying error so
you can distinguish a missing/invalid key from an unauthorized model name. Every
`--llm` run calls `check_client()` before starting sessions, failing in seconds
rather than after a full run's worth of work.

## How it judges

Work is split into one session per TypeScript container — e.g. `(globals).Date`,
`node:fs` (with free functions grouped by module) — in chunks of at most 30
symbols (`session_chunk()` in `baml_src/align.baml`). Grouping by container lets
a session share context across related members: once it has resolved `Date` to
`baml.time.Instant`, judging `Date.now` is immediate.

Each session is a multi-turn loop (`run_session` in `baml_src/align.baml`). It
receives the BAML core skill up front (fetched from `BoundaryML/baml-skill` and
cached at `data/baml_skill.md`) and four read-only lookup tools
(`baml_src/toolbox.baml`):

| tool | what it runs |
|---|---|
| `describe` | `baml describe --budget 200 --color never NAME` — one symbol or namespace with its members and references |
| `search` | `baml describe --search --limit 25 --color never QUERY` — free-text search over symbol names and docstrings |
| `examples` | `git grep` over `baml_language/crates/baml_builtins2/*.baml` and `baml_language/crates/baml_tests/*.baml` |
| `docs` | one `##` section of `baml_language/TYPE_SYSTEM.md` |

Nothing is handed to the model as a precomputed shortlist: string similarity
cannot surface `baml.sys.run` or `baml.sys.subprocess` when the question is
`child_process.spawn`.

Before a session's findings are accepted (`finding_fault` in
`baml_src/align.baml`), they must pass validation:

- **Completeness**: every TypeScript symbol in the chunk has an answer. Missing
  symbols are sent back in a retry turn without repeating already-accepted
  findings.
- **Valid symbols & verdicts**: every BAML symbol path resolves against the
  exported BAML surface; `match` and `divergent` must name at least one BAML
  symbol; `divergent` must explain how the two differ in `divergence`, and other
  verdicts must not set `divergence`.
- **Compiling examples**: any attached BAML code example is compiled in a
  temporary project under `data/scratch/` with `baml check`. Compilation errors
  are returned so the model can fix or drop the example.

If answer retries are exhausted, valid findings whose only fault was a broken
example are salvaged with the example removed, and any remaining unresolved
symbols stay unjudged rather than being silently recorded as `none`.

## What it produces

`tools/stdlib-matrix/run` writes three files under `report/` (gitignored along
with `data/`):

- `report/matrix.json` — canonical format v2 report containing provenance, both
  extracted surfaces, judgements, session failures, and summary counts.
- `report/matrix.md` — rendered Markdown summary and tables.
- `report/last-run.json` — raw JSON output from `baml-cli` saved before
  post-processing, so model work is preserved even if formatting fails.

Each judgement records a verdict — `match`, `divergent`, `unnecessary`, or
`none` — along with any BAML symbol paths, confidence, reasoning, optional
divergence note, and optional compiled code example.

`unnecessary` is distinct from `none`. For example, `Array.isArray` is not
missing from BAML and has no library counterpart: BAML checks union types with
pattern matching (`foo is int[]`), and recording `none` would lose that
explanation.

Note the asymmetry in the counts (`MatrixCounts` in `baml_src/report.baml`):
`unmatched` counts TypeScript symbols explicitly judged `none`, whereas
`baml_unclaimed` counts BAML symbols that no judgement happened to name. The
latter is silence rather than a finding, so the two counts must not be combined.

The web viewer at `typescript2/app-stdlib-matrix` fetches `matrix.json` at
runtime.

## Incremental runs & staleness checks

A cold run is roughly two hundred sessions, each allowed up to 6 lookup rounds
and up to 3 answer attempts (`step_limit = 10` in `baml_src/align.baml`), with
8 sessions in flight by default (`--concurrency N` overrides this).

- **`--previous PATH`** carries a judgement forward when the TypeScript symbol,
  its references, and every BAML symbol it names (transitively via
  `is_fresh_transitively` in `baml_src/revision.baml`) are unchanged. A release
  touching one namespace re-judges only the affected symbols.
- **Absences (`none`)** are handled separately in `judgement_carries`: they
  carry forward unless the BAML surface **gained** a new symbol
  (`baml_surface_grew`). Only new surface normally falsifies "nothing does this",
  avoiding re-judging every absence on routine edits. (`unnecessary` verdicts
  that name no BAML symbols likewise carry forward while the TypeScript symbol
  is unchanged.)
- **`--review-all`** (requires `--previous` and `--llm`) carries nothing forward
  and sends every symbol back to a session with its previous conclusion shown.
  Use it when prompts or language semantics change rather than the exported
  surface.
- **`--check --baseline PATH`** writes no report and compares provenance inputs
  (`baml_surface_sha256`, `export_format_version`, `typescript_version`, and
  `types_node_version`), exiting `0` when up to date, `1` when inputs moved, or
  `2` on tool error. It refreshes `data/` unless `--skip-extract` is passed, and
  refuses `--llm` and `--concurrency`.

## Publishing

`.github/workflows/pages.yml` builds and deploys the entire GitHub Pages site —
the stdlib matrix at the root and the type-system quiz under `type-quiz/` — in a
single deployment so neither overwrites the other.

The workflow runs on pushes to `main` and `canary` touching the BAML stdlib
(`baml_language/crates/baml_builtins2/baml_std/**`), `tools/stdlib-matrix/**`,
`typescript2/app-stdlib-matrix/**`, `package.json`, `pnpm-lock.yaml`, the quiz
sources, or the workflow itself, as well as on `workflow_dispatch`. The `deploy`
job publishes commits on the repository's default branch (`main` or `canary`).

On each run, the `matrix` job:

1. Fetches the currently published `matrix.json` and `matrix.md` from
   `STDLIB_MATRIX_URL` (default `https://boundaryml.github.io/baml`). A fetch
   failure errors out rather than silently paying for a cold run; trigger a
   deliberate cold run via `workflow_dispatch` with `force=true`. A published
   report whose `format_version` is not `2` is treated as absent and triggers a
   full re-judgement.
2. Runs `tools/stdlib-matrix/run --check --baseline previous.json` to skip
   judging when inputs have not moved (unless `force=true` or no v2 report is
   published).
3. When judging runs, passes `--previous previous.json` (if available) and
   `--skip-extract` (when step 2 already extracted `data/`), writing directly to
   `typescript2/app-stdlib-matrix/public/matrix.json`.
4. Gates publication on **coverage, not perfection**: transient session failures
   are emitted as warnings, and the new report is rejected if more than half of
   all TypeScript symbols went unjudged (`unjudged * 2 > ts_symbols`) or if it
   leaves more symbols unjudged than the currently published report.
5. Builds `typescript2/app-stdlib-matrix` with either the fresh report or the
   fetched previous report so the full Pages site stays intact on deploy.

External configuration required outside the repository:

1. **GitHub Pages enabled** with source set to *GitHub Actions*.
2. **`OPENAI_API_KEY`** secret in the `boundary-tools-prod` environment.
3. Optionally **`STDLIB_MATRIX_URL`** as a repository variable if the site is
   served somewhere other than `https://boundaryml.github.io/baml`.
