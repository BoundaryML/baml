# BAML Compiler & Runtime Tests

This crate contains compiler, type-system, formatter, native Cranelift, and WebAssembly tests and benchmarks for BAML.

## Test corpora & suites

- `baml_src/` — single BAML project holding **everything expected to compile cleanly**:
  - `<name>/` namespaces: runtime tests executed by `baml test` (driven by `../baml_cli/tests/baml_corpus.rs` using the default `offline` profile in `baml.toml`). Selected suites are also compiled and executed on the Cranelift and WebAssembly backends via `tests/common/corpus_suites.rs`.
  - `fixtures/<name>/` namespaces: compile-only compiler-phase fixtures. They are excluded from runtime execution (`-x root.fixtures.` in `baml.toml`), checked and MIR-linked in a single compile pass by `src/corpus.rs`, and only the curated examples in `src/corpus_snapshot_policy.rs` get textual phase snapshots. Every file in `baml_src/` is formatted and checked for idempotency by `corpus::corpus_formatter`.
- `native_baml_src/` — additional BAML test suites compiled and executed through both the Cranelift native backend (`tests/cranelift_e2e.rs`) and the WebAssembly backend (`tests/wasm_e2e.rs`), registered alongside `baml_src/` suites in `tests/common/corpus_suites.rs`.
- `projects/{broken_syntax,diagnostic_errors}/` — isolated projects that must **fail** to compile. `build.rs` generates one test module per project in `src/generated_tests.rs` with tier-invariant assertions:
  - `broken_syntax/`: must emit at least one parse error; snapshots CST (`02_cst`) and diagnostics (`05_diagnostics`).
  - `diagnostic_errors/`: must emit zero parse errors and at least one semantic error; snapshots diagnostics (`05_diagnostics`) and per-file formatting with idempotency checks (`10_formatter__*`), plus HIR recovery (`03_hir`) only for the policy-selected projects in `DIAGNOSTIC_ERROR_HIR_SNAPSHOTS` in `build.rs`.
  - Projects named `parser_*` additionally generate CST (`02_cst`) and lossless-tree (`test_09_tree_lossless`) tests.
- `projects/empty/` — comment-only baseline project used by `benches/compiler_benchmark.rs` to measure fixed compilation overhead.
- `projects/parser_stress/` — large/stress `.baml` input excluded from `build.rs` test generation and used by `baml_compiler2_ast`'s `syntax_benchmark` and `baml_parser/tests/memory.rs`.
- `src/type_spec/fixtures/` — caret-annotated type-system fixtures checked by `src/type_spec/fixtures.rs` (including an optional `pending/` subdirectory for `// pending: <slice> <reason>` fixtures).
- `tests/` — Rust integration tests covering Cranelift native codegen (`cranelift_e2e.rs`), WebAssembly codegen (`wasm_e2e.rs`), generated `std_*` crate sync (`native_codegen_e2e.rs`), `.bmeta`/`.bcu` artifact determinism (`artifact_determinism.rs`), package interfaces (`hir_ty_package_interface.rs`), inline functions (`bep_105_inline_functions.rs`), default impls (`default_impls.rs`), formatter value preservation (`backtick_fmt_value_preservation.rs`), incremental typing, and runtime security/edge cases.

## Adding tests

- **Executable runtime test**: add a `test`/`testset` block in an existing or new `baml_src/<name>/` namespace (or add a suite under `native_baml_src/<name>/` and register it in `tests/common/corpus_suites.rs` to run under both Cranelift and WebAssembly).
- **Compile-only compiler fixture**: add files under `baml_src/fixtures/<name>/`. New fixtures produce **no IR or formatter snapshots by default** — prefer an assertion for the specific property being tested. When a textual golden is the right regression test, add a focused example with a rationale to `src/corpus_snapshot_policy.rs` (including exact source-level function names for `MIR`), then run:

  ```bash
  cargo insta test --test-runner=nextest --dnd --accept -p baml_tests -- corpus_
  ```

- **Must-fail project**: add a project folder under `projects/broken_syntax/` (parse errors) or `projects/diagnostic_errors/` (semantic errors only) — `build.rs` generates its tests automatically. Only add an entry to `DIAGNOSTIC_ERROR_HIR_SNAPSHOTS` in `build.rs` when HIR recovery itself needs a golden snapshot.
- **Type-system fixture**: add a `.baml` file under `src/type_spec/fixtures/`. Every fixture checks its caret type/error annotations (with a clean-by-default error channel). Only the named `SNAPSHOT_EXAMPLES` in `src/type_spec/fixtures.rs` render full node dumps — do not add a dump just because another fixture was added.

  `type_spec::fixtures::conforming_fixtures` runs in a private Rayon pool sized by `FIXTURE_WORKERS` (`4`) in `src/type_spec/fixtures.rs`, with a fresh compiler database per fixture and results/snapshots processed in fixture order on the test thread. Keep `threads-required` in `../../.config/nextest.toml` aligned with `FIXTURE_WORKERS`.

## Running tests

```bash
# Run compiler and integration tests (the baml_src runtime corpus is owned by baml_cli)
cargo nextest run -p baml_tests

# Run the corpus snapshots, formatter, and policy/inventory checks
cargo nextest run -p baml_tests --lib -E 'test(/^corpus::/)'

# Run one failing-tier project's tests
cargo nextest run -p baml_tests --lib -E 'test(/my_project/)'

# Update snapshots
cargo insta test --test-runner=nextest --accept -p baml_tests

# Build the CLI and execute the runtime corpus the way CI does
cargo nextest run -p baml_cli --test baml_corpus
```

### Live LLM provider tests

The `llm_providers::live` test group exercises live API calls (`hello world` normal/streamed, `${cache()}`, and OpenAI Structured Outputs) across Anthropic, Bedrock, OpenAI, Azure, Gemini, and Vertex clients. It is excluded by the default `offline` profile in `baml.toml`; see [Live LLM provider tests](baml_src/llm_providers/README.md) for the Infisical command and required credentials.

## Snapshot policy & layout

Corpus goldens live under `snapshots/baml_src/` mirroring source paths, and are intentionally sparse:

- **Phase & formatter goldens** (`HIR`, `MIR`, `FORMATTER`) are controlled exclusively by `src/corpus_snapshot_policy.rs`.
  - `hir.snap` and `mir.snap` are written beneath the selected source's namespace directory; `MIR` selects specific functions ordered by source position.
  - Formatter goldens use `<file stem>.fmt.snap`; all other corpus files still undergo format-success and idempotency checks.
  - Whole-stdlib phase dumps are intentionally absent.
- **Diagnostics goldens**: nonempty warning groups are snapshotted exhaustively as `diagnostics.snap` (plus `stdlib/diagnostics.snap` and `_unlocated.diagnostics.snap` when applicable). The corpus-wide "zero errors" rule is a hard assertion in `corpus::corpus_snapshots` rather than a snapshot, and the same pass verifies that full-corpus MIR linking succeeds cleanly.
- **Policy & inventory enforcement**:
  - `corpus::snapshot_policy_is_valid` and `corpus::snapshot_inventory_matches_policy` fail on missing selectors, duplicate destinations, or missing/orphaned goldens.
  - `type_spec::fixtures::snapshot_examples_are_valid` enforces exact parity between `SNAPSHOT_EXAMPLES` and `src/type_spec/snapshots/`.
  - `build.rs` validates `DIAGNOSTIC_ERROR_HIR_SNAPSHOTS`.
- **Cleaning up removed warning snapshots**: a namespace with no diagnostics has no `diagnostics.snap`. After fixing the last warning in a namespace, delete the leftover snapshot with:

  ```bash
  cargo insta test --test-runner=nextest --accept --unreferenced=delete -p baml_tests
  ```

## Benchmarks

```bash
# Whole-pipeline compiler benchmark (projects/empty baseline and full baml_src/ corpus)
cargo bench -p baml_tests --bench compiler_benchmark

# Syntax-layer benchmarks live in baml_compiler2_ast
cargo bench -p baml_compiler2_ast --bench syntax_benchmark
```
