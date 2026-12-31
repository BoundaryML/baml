# BAML Language Testing Guide

## Where does a new test go?

Answer one question first: **what is the test actually about?**

| The subject of the test | Where it goes |
|---|---|
| BAML *behavior* — run code, assert a value or a catchable throw | `crates/baml_tests/baml_src/<topic>/` as a `test` block |
| A compile **error** (or intentionally broken syntax) | `crates/baml_tests/projects/diagnostic_errors/` or `projects/broken_syntax/` |
| Compiler IR / formatter goldens for code that compiles | `crates/baml_tests/baml_src/fixtures/<topic>/`; goldens are opt-in via `crates/baml_tests/src/corpus_snapshot_policy.rs` |
| Something only Rust can see — heap/GC/runtime internals, host arg marshalling, wall-clock timing, Salsa invalidation, Cranelift/WASM codegen, CLI/LSP surface | A Rust test in the owning crate |

**The default is a BAML `test` block.** If you find yourself writing a Rust test
that compiles a BAML string, runs a function, and asserts the returned value,
stop — that test belongs in `crates/baml_tests/baml_src/`. The whole corpus
compiles *once* for the entire suite, whereas each Rust test pays its own
compile.

Writing a corpus test is just:

```baml
// crates/baml_tests/baml_src/<topic>/<topic>.baml
function add(a: int, b: int) -> int { a + b }

test "adds two ints" {
  assert.equal(add(2, 3), 5)
}
```

Run the corpus the way CI does with `cargo nextest run -p baml_cli --test baml_corpus`,
or directly with:

```bash
BAML_CLI_ALLOW_DIRECT=1 target/debug/baml-cli test --project-dir crates/baml_tests/baml_src
```

Pass `-i "<selector>"` to filter to specific tests. See `crates/baml_tests/README.md`
for the corpus layout (including `native_baml_src/` for Cranelift/WASM suites)
and `crates/baml_tests/baml.toml` for the default `offline` profile (which
excludes `::live::` and `root.fixtures.`).

A Rust test is the right call when BAML genuinely cannot observe the thing — for
example, `crates/bex2_heap/tests/heap_tests.rs` exercises heap layout, GC
collection, and safepoints directly, and
`crates/baml_tests/tests/incremental_typing_repro.rs` drives Salsa incremental
re-checking directly.

## Rust tests: import the prefixed database helpers

A fresh `ProjectDatabase` re-derives typed interfaces for the entire embedded
stdlib (~149 `.baml` files under `crates/baml_builtins2/baml_std/`), repeating
far more work than a small test snippet needs. Because `cargo nextest` runs each
test in its own process, an in-process cache cannot amortize that; instead,
`baml_test_support`'s build script precomputes the stdlib typed-interface
artifact (`StdlibPrefix`) once at build time.

Add `baml_test_support` as a dev-dependency and import its helpers. It depends
only on `baml_db` and `baml_version`, so crates do not need a dependency on the
full `baml_tests` harness. Callers that already depend on `baml_tests` can also
use `baml_tests::stdlib_prefix` (which re-exports `baml_test_support::*`).

```rust
// slow — re-derives stdlib interfaces on every test
use baml_db::{collect_diagnostics, testing::setup_test_db};

// fast — seeds the build-time stdlib interface slice
use baml_test_support::{check_user_files, setup_test_db};
```

| Need | Use |
|---|---|
| A single-file test database | `baml_test_support::setup_test_db` |
| Several files in one test project | `baml_test_support::setup_multi_file_db` |
| Diagnostics for user files only | `baml_test_support::check_user_files` (**not** `collect_diagnostics`) |
| Assert zero error diagnostics in user files | `baml_test_support::assert_no_user_diagnostic_errors` |
| Raw `StdlibPrefix` artifact | `baml_test_support::prefix()` |

`check_user_files` checks only the project's own workspace files plus the
package-level pass instead of re-checking every stdlib file. That narrowing is
sound for write-once/read-once test databases (it is *not* safe for the LSP's
long-lived incremental database, which is why `collect_diagnostics` still checks
everything).

The stdlib *sources* remain installed in the database while per-package
`PackageInterface` derivation reads the seeded `StdlibPrefix`. Mounting the
stdlib as a source-less precompiled package (as runtime
`reflect.Package.compile` does) is deliberately *not* used here — without stdlib
bodies, checks that inspect stdlib bodies or declaration sites (such as `E0153`)
would go silent.

## Test Suites

| Suite | Location | Purpose |
|---|---|---|
| `baml_tests` | `crates/baml_tests/` | Corpus compiler-phase & formatter snapshots, failing-tier project tests (`broken_syntax`, `diagnostic_errors`), type-spec fixtures, Cranelift/WASM e2e tests (`cranelift_e2e.rs`, `wasm_e2e.rs`), and compiler/runtime integration tests |
| `baml_cli` | `crates/baml_cli/` | CLI unit/e2e tests and `tests/baml_corpus.rs` (executes `crates/baml_tests/baml_src` using Cargo's prebuilt `baml-cli`) |
| `baml_ide` | `crates/baml_ide/` | Editor/agent query surface: hover, definition, usages, completion, rename, tokens, outline, describe, search (`insta` snapshots) |
| `baml_lsp` / `baml_lsp_server` | `crates/baml_lsp/`, `crates/baml_lsp_server/` | Protocol layer, substrate/protocol tests, and `tests/stdio_e2e.rs` |

## Workflow: Debugging a Failing Test

### 1. Run the relevant suite

```bash
cargo nextest run -p baml_ide -p baml_lsp -p baml_lsp_server
```

Cursor-position fixtures live inline in each `baml_ide` feature module.

### 2. Create a minimal repro in `baml_tests`

If the repro **compiles cleanly** and you want to check compiler behavior or IR,
add a fixture under `baml_src/fixtures/`:

```bash
mkdir -p crates/baml_tests/baml_src/fixtures/my_repro/
# write crates/baml_tests/baml_src/fixtures/my_repro/repro.baml
```

If the repro **must fail to compile**, add an isolated project instead (tests
are generated automatically by `crates/baml_tests/build.rs`):

```bash
mkdir -p crates/baml_tests/projects/diagnostic_errors/my_repro/   # semantic errors
mkdir -p crates/baml_tests/projects/broken_syntax/my_repro/       # parse errors
```

### 3. Opt into golden snapshots only when needed

All corpus files are checked, MIR-linked, and formatted (with idempotency
checks), but only examples explicitly listed in
`crates/baml_tests/src/corpus_snapshot_policy.rs` produce textual HIR, MIR, or
formatter goldens. Prefer focused assertions over broad snapshots. When a golden
is warranted, register its phase, rationale, and (for MIR) exact source-level
function names in `corpus_snapshot_policy.rs`. Non-empty diagnostic groups
remain exhaustive. Do not add blanket snapshots of new namespaces or stdlib
packages.

Run tests **without** `--accept` first to inspect diffs and confirm the new
behavior is actually what you expect (an existing fixture with no diagnostics
does not guarantee the code is valid if a check has not been implemented yet).
Never hand-edit snapshot files; update them through `cargo insta`:

```bash
cargo insta test --test-runner=nextest --accept -p baml_tests
```

If fixing the last warning in a namespace leaves an obsolete `diagnostics.snap`
behind, remove unreferenced snapshots with:

```bash
cargo insta test --test-runner=nextest --accept --unreferenced=delete -p baml_tests
```

### 4. Inspect the snapshots

Selected corpus fixture snapshots mirror source paths under
`crates/baml_tests/snapshots/baml_src/fixtures/<name>/`:

| Snapshot | Contents |
|---|---|
| `hir.snap` | HIR (canonical item tree) |
| `mir.snap` | Selected function MIR |
| `<file_stem>.fmt.snap` | Formatter golden |
| `diagnostics.snap` | Warnings for that namespace (errors fail the corpus test outright) |

Failing-tier project snapshots land under
`crates/baml_tests/snapshots/{diagnostic_errors,broken_syntax}/<name>/`.

### 5. Fix and verify

Edit the owning compiler crate (`baml_syntax`, `baml_parser`, `baml_compiler2_ast`,
`baml_compiler2_hir`, `baml_compiler2_hir_ty`, `baml_compiler2_mir`,
`baml_mir_linker`, `baml_cranelift`, `baml_wasm`, etc.), update any affected
`baml_tests` / `baml_ide` snapshots via `cargo insta`, and verify:

```bash
# Library unit tests
cargo test --lib

# Compiler & snapshot suites
cargo nextest run -p baml_tests

# Runtime corpus (as run in CI)
cargo nextest run -p baml_cli --test baml_corpus

# Editor & LSP suites
cargo nextest run -p baml_ide -p baml_lsp -p baml_lsp_server
```

## Quick Commands

All commands below assume working directory `baml_language/`.

```bash
# Run a specific failing-tier project or test by name
cargo nextest run -p baml_tests -E 'test(/my_project_name/)'

# Run all baml_tests targets
cargo nextest run -p baml_tests

# Run corpus snapshots, formatter checks, and policy/inventory validation
cargo nextest run -p baml_tests --lib -E 'test(/^corpus::/)'

# Run just the corpus snapshot & formatter tests (single compile)
cargo nextest run -p baml_tests --lib -E 'test(/corpus_/)'

# Build and execute the BAML runtime corpus the way CI does
cargo nextest run -p baml_cli --test baml_corpus

# Execute the BAML runtime corpus directly with the local CLI
BAML_CLI_ALLOW_DIRECT=1 target/debug/baml-cli test --project-dir crates/baml_tests/baml_src

# Run editor-surface and LSP tests
cargo nextest run -p baml_ide -p baml_lsp -p baml_lsp_server

# Accept pending snapshots (baml_tests or baml_ide)
cargo insta test --test-runner=nextest --accept -p baml_tests
cargo insta test --test-runner=nextest --accept -p baml_ide

# Review snapshots interactively
cargo insta review
```

## Key Compiler Files

- **Token table and lexer**: `crates/baml_syntax/src/token.rs`, `crates/baml_syntax/src/lexer.rs`
- **Syntax nodes**: `crates/baml_syntax/src/nodes/`
- **Parser**: `crates/baml_parser/src/` (`items.rs`, `types.rs`, `expr.rs`, `stmts.rs`, `patterns.rs`, `templates.rs`)
- **AST lowering**: `crates/baml_compiler2_ast/src/lower_tree/`
- **HIR lowering**: `crates/baml_compiler2_hir/src/body.rs`
- **Type checking & inference**: `crates/baml_compiler2_hir_ty/src/` (`infer.rs`, `infer/`, `diagnostics.rs`, `method_resolution.rs`)
- **MIR lowering & optimization**: `crates/baml_compiler2_mir/src/`
- **MIR linking**: `crates/baml_mir_linker/src/`
- **Native & WASM codegen**: `crates/baml_cranelift/src/`, `crates/baml_native_compiler/src/`, `crates/baml_wasm/src/`, `crates/baml_wasm_compiler/src/`

---

# End-to-End Testing (Running Real BAML Programs)

The suites above test compiler internals and the corpus. Use the local CLI when
testing BAML **end-to-end as a user would**: writing a `.baml` program, checking
it, running functions, and running `test` blocks.

## The binary

Build and use the local dev CLI from `baml_language/` (do **not** use a globally
installed `baml` binary):

```bash
cargo build -p baml_cli                        # produces target/debug/baml-cli
cargo build -p bex2_runtime -p baml_native_compiler \
  -p std_core -p std_env -p std_io -p std_sys -p std_process \
  -p std_fs -p std_net -p std_http -p std_ws -p std_json \
  -p std_time -p std_random -p std_regex -p std_crypto \
  -p std_csv -p std_toml -p std_url -p std_yaml -p std_glob \
  -p std_archive -p std_sap \
  --features bex2_runtime/entry                # produces target/debug/libbex2_runtime.a + libstd_*.a + libbaml_native_compiler.a
export BAML_CLI_ALLOW_DIRECT=1                 # suppresses the direct-invocation warning
BAML="$PWD/target/debug/baml-cli"
```

The crate is `baml_cli`, while the binary is `baml-cli` (hyphen). Without
`BAML_CLI_ALLOW_DIRECT=1`, it prints a stderr warning recommending the `baml`
wrapper; setting `BAML_CLI_ALLOW_DIRECT=1` silences it cleanly.

## `baml describe` — live stdlib, project, and keyword docs

The stdlib is large (~149 `.baml` files under `crates/baml_builtins2/baml_std/`).
Do not guess symbol names or signatures — query the binary:

```bash
$BAML describe                       # list symbols in the loaded project
$BAML describe baml                  # top-level stdlib namespaces, types, and functions
$BAML describe baml.json             # drill into a namespace
$BAML describe Array                 # drill into a type -> methods + docs
$BAML describe String --limit 200    # default --limit is 30; raise to see everything
$BAML describe match                 # keyword documentation
$BAML describe --search 'read a file' # search stdlib/project by description
$BAML describe <YourSymbol>          # also works on user project symbols
```

From inside a project directory it discovers `baml.toml` automatically; from
elsewhere pass `--project-dir <dir>` (or `--workspace` to inspect across all
packages in a workspace).

## Setting up a project

```bash
$BAML init <dir> --name <name>       # scaffolds <dir>/baml.toml + <dir>/baml_src/main.baml
                                     # (refuses to clobber an existing baml.toml)
$BAML new <dir>                      # creates a fresh project directory (errors if it exists)
```

A minimal `baml.toml` is just `[package]\nname = "..."` with sources under
`baml_src/**.baml`. An optional `[scripts]` table aliases `baml run` targets
using `[--function <name>] [-- <target-args>...]` (for example,
`dev = "--function main"`).

## Running code

```bash
# Evaluate a one-off expression (works without a project, or with --file / --project-dir;
# also accepts `-e @file` or `-e -` for stdin):
$BAML run -e '1 + 2'                                  # -> 3
$BAML run -e 'own xs = [3, 1, 2]; xs.length()'        # -> 3
$BAML run -e 'string.from(6)'                         # -> "6"

# Run a single named function in the loaded project:
$BAML run main                                        # zero-arg function
$BAML run greet -- --name "Ada"                       # scalar args after `--`
$BAML run total -- --json-args '{"xs":[3,1,2]}'       # collection/class/union args via --json-args
$BAML run greet -- --help                             # inspect generated CLI flags for a target

# Run via explicit --function (repeatable; target name is repeated as a subcommand after `--`):
$BAML run --function greet -- greet --name "Ada"

# Run a standalone file or inspect available targets:
$BAML run --file script.baml
$BAML run --list

# Run via WASM (requires Node.js on PATH and prebuilt wasm32 archives).
# Build the wasm32 archives from `baml_language/` once, then pass `--project-dir` or run from your project dir using `BAML_LANG`:
BAML_LANG="$PWD"   # set while in `baml_language/`
"$BAML_LANG/scripts/build-wasm-libs.sh" --profile dev --out-dir "$BAML_LANG/target/lib/wasm32-unknown-unknown"
BAML_WASM_RUNTIME_LIB="$BAML_LANG/target/lib/wasm32-unknown-unknown/libbex2_wasm_runtime.a" \
  $BAML run --wasm --project-dir <your-project-dir> main

# If the project's `main` reaches `reflect.Package.compile`, it also needs the
# `baml_wasm_compiler.wasm` sidecar. Build the full wasm32 bundle (runtime, stdlib,
# and compiler sidecar) into `$BAML_LANG/target/lib/wasm32-unknown-unknown/` and
# point the CLI at both the runtime archive and compiler sidecar:
python3 "$BAML_LANG/../scripts/baml-native-toolchain" build-libs \
  --out "$BAML_LANG/target" --target wasm32-unknown-unknown
BAML_WASM_RUNTIME_LIB="$BAML_LANG/target/lib/wasm32-unknown-unknown/libbex2_wasm_runtime.a" \
BAML_WASM_COMPILER="$BAML_LANG/target/lib/wasm32-unknown-unknown/baml_wasm_compiler.wasm" \
  $BAML run --wasm --project-dir <your-project-dir> main

# Type-check a project without running:
$BAML check
```

Note on `--json-args`: it goes **after** `--` (or after the repeated subcommand
name when using `--function`), takes a JSON object mapping parameter names to
values, and is required for non-scalar parameters (arrays, maps, classes,
unions). Compile errors print diagnostics with `E####` codes and exit non-zero.

## Tests and assertions

```bash
$BAML test --list                    # discover tests without running
$BAML test                           # run all tests in the active profile
$BAML test -i "<selector>"           # include by substring or anchored glob (e.g. "root.math::*")
$BAML test -x "<selector>"           # exclude (excludes always win)
$BAML test --profile <name>          # run a named profile from baml.toml (or --no-profile)
```

- A standalone test needs no wrapper: `test "name" { ... }`. `testset "name" { ... }`
  only groups tests.
- Assertions live in the `assert` namespace (`crates/baml_builtins2/baml_std/assert/assert.baml`):
  - `assert.is_true(condition)`
  - `assert.equal(actual, expected)`
  - `assert.approx_equal(actual, expected, eps)`
  - `assert.not_null(value)`
  - `assert.contains(haystack, needle)`
  - `assert.is_type<T>(actual)`
- Failing assertions throw `baml.panics.AssertionFailed`. For a single test run
  without a custom runner (such as `testing.Retry` or `testing.Quorum`), a test
  passes iff its body completes without an uncaught throw.
- LLM functions hit the network — do **not** rely on live LLM calls in
  deterministic e2e tests. Test deterministic logic directly, and test output
  parsing via the generated `Fn$parse(raw)` companion or `baml.json.decode<T>(...)`
  against canned inputs.

## A known-good reference program

```baml
function sum_list(xs: int[]) -> string {
  own total = 0;
  for (own x in xs) {
    total += x;
  }
  return "sum=" + string.from(total); // or `sum=${total}`
}

test "sums a list" {
  assert.equal(sum_list([3, 1, 2]), "sum=6")
}
```

## Language cheat-sheet (common gotchas)

BAML is expression-oriented and TypeScript-like with `snake_case` stdlib methods.
When unsure of any signature or keyword, run `baml describe`.

1. **Classes & methods**: Class fields require a colon (`name: type`), and
   `baml fmt` normalizes them to `name: type,` (trailing comma). Construct with
   `Point { x: 1 }`. Instance methods take an explicit `self`; static methods
   omit `self`.
2. **Expression-oriented blocks**: The last expression in a block is its value.
   Early returns use `return x;`. A `-> void` function or `test` body must end
   in a statement — add a trailing `;` if the last line produces a value.
3. **Loops & branching**: `for (own x in xs)` iterates values and requires `own`.
   `if`, `match`, and blocks are expressions: `match (v) { 0 => "a", _ => "b" }`.
4. **Conversions, indexing, closures, and maps**:
   - No implicit `int`→`string` coercion with `+` (`"n=" + 5` will not compile);
     use `string.from(5)`, `x.to_string()`, or template strings `` `n=${x}` ``.
   - Indexing out of bounds panics — use `.at(i)` on arrays or `.get(k)` on maps
     to get `T?`.
   - Closures are `(x: T) -> R { ... }` (the `=>` arrow is also accepted and
     normalized to `->` by `baml fmt`). `.map` / `.filter` return arrays directly.
   - Maps support any key type implementing `baml.Hash` and `baml.ops.Equals`
     (JSON and SDK boundaries still require string keys).
5. **Errors vs. panics**:
   - `catch` arms are type-only and non-exhaustive: `f(x) catch (e) { BadInput => fallback }`.
   - `catch_all` must cover every declared `throws` type (`E0062`).
   - Panics (implementing `baml.panics.Panic`, e.g. `baml.panics.IndexOutOfBounds`,
     `baml.panics.AssertionFailed`) are not declared errors: bare `_` in `catch`
     or `catch_all` lets them propagate. Intercept a specific panic by naming it
     explicitly, or catch all panics at a `catch_all_panics` boundary.

## Recommended e2e workflow

`baml describe baml` → sketch the program → iterate with `baml run -e` /
`baml check` → `baml describe <symbol>` whenever you need a signature →
`baml test` → `baml fmt`.

## Finding and reporting language bugs end-to-end

When something behaves unexpectedly, prove it is a language/compiler bug rather
than user code:

1. Reduce to the **smallest** `.baml` snippet (or `baml run -e` one-liner) that
   still reproduces the issue.
2. Confirm the intended behavior via `baml describe` or the stdlib source under
   `crates/baml_builtins2/baml_std/`.
3. Record an exact repro: minimal source, exact command, observed vs. expected
   output, and any `E####` error code or runtime throw. Classify severity:
   `crash` (compiler/runtime panic or internal error) > `wrong-result` >
   `spurious-compile-error` > `missing-error` > `bad-diagnostic`.
4. Note construct boundaries (e.g., only inside a `test` block, closure, or
   generic function) — they narrow down the root cause quickly.
