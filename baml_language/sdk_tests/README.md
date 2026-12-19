# BAML SDK Tests

BAML generates typed host-language SDKs bound to a project's BAML types and
functions. This directory contains the end-to-end test suites for those
generated SDKs, exercising both the `sdkgen_*` emitters and the underlying
FFI/bridge runtimes.

Run all commands below from `baml_language/`.

## Running SDK Tests

```bash
# Run SDK tests for a specific generator crate.
cargo nextest run -p sdk_test_python_pydantic2
cargo nextest run -p sdk_test_typescript
cargo nextest run -p sdk_test_typescript_web
cargo nextest run -p sdk_test_rust
cargo nextest run -p sdk_test_go
cargo nextest run -p sdk_test_java
cargo nextest run -p sdk_test_cpp
cargo nextest run -p sdk_test_csharp
cargo nextest run -p sdk_test_swift          # macOS only in nextest config
cargo nextest run -p sdk_test_ruby_sorbet

# Or filter to a single fixture / host-language runner.
cargo nextest run -p sdk_test_python_pydantic2 function_calls::pytest
cargo nextest run -p sdk_test_typescript function_calls::vitest_node
cargo nextest run -p sdk_test_typescript_web function_calls::vitest_web
cargo nextest run -p sdk_test_typescript_web function_calls::vitest_workers
cargo nextest run -p sdk_test_rust function_calls::cargo_test
cargo nextest run -p sdk_test_go function_calls::go_test
cargo nextest run -p sdk_test_java function_calls::junit
cargo nextest run -p sdk_test_cpp function_calls::run
cargo nextest run -p sdk_test_swift function_calls::swift_test
cargo nextest run -p sdk_test_ruby_sorbet bridge_tests::loader_and_lifecycle
```

> SDK tests must be run with `cargo nextest run`, not plain `cargo test`.
> `baml_language/.config/nextest.toml` wires each crate's `setup.sh` /
> `setup.ps1` script to run `sdk_test_codegen`, rebuild the bridge library, and
> install host-language dependencies before tests execute. Plain `cargo test`
> skips those setup scripts and fails `setup_guard::ran`. See
> [DEVELOPMENT.md](./DEVELOPMENT.md) for the harness architecture.

## SDK Test Crates & Coverage

Each SDK consists of a runtime bridge (FFI/native/WASM) and an SDK generator
(`sdkgen_*`):

| Test Crate | Generator Dir | Bridge / Runtime | SDK Generator | Corpus & Notes |
| --- | --- | --- | --- | --- |
| `sdk_test_python_pydantic2` | `crates/python_pydantic2` | `sdks/python/rust/bridge_python`, `sdks/python/src/baml_bridge` | `sdks/python/rust/sdkgen_python_pydantic2` | Shared corpus (`ruff`, `pyright`, `pytest`) |
| `sdk_test_typescript` | `crates/typescript` | `sdks/typescript/bridge_typescript` | `sdks/typescript/sdkgen_typescript_shared` | Shared corpus (`bridge_typescript::attw`, `esm_node`, `tsc_node`, `vitest_node`) |
| `sdk_test_typescript_web` | `crates/typescript_web` | `sdks/typescript/bridge_typescript_web` | `sdks/typescript/sdkgen_typescript_shared` | Shared corpus (`esm_{web,workers}`, `tsc_{web,workers}`, `vitest_{web,workers}`); reads tests from `crates/typescript` |
| `sdk_test_rust` | `crates/rust` | `crates/bridge_cffi`, `sdks/rust/bridge_rust` | `sdks/rust/sdkgen_rust` | Shared corpus (`fmt`, `clippy`, `cargo_test`); per-file compile gating via `TEST_MODS` |
| `sdk_test_go` | `crates/go` | `crates/bridge_cffi`, `sdks/go/baml_go` | `sdks/go/sdkgen_go` | Shared corpus + synthetic `package_edges` + `gofmt` check |
| `sdk_test_java` | `crates/java` | `sdks/java/bridge_java`, `sdks/java/baml_bridge` | `sdks/java/sdkgen_java` | Shared corpus (`junit`; `unsupported_only` gated `later`) |
| `sdk_test_cpp` | `crates/cpp` | `crates/bridge_cffi`, `sdks/cpp/bridge_cpp` | `sdks/cpp/sdkgen_cpp` | Shared corpus (`run` via CMake `test.sh`) |
| `sdk_test_csharp` | `crates/csharp` | `crates/bridge_cffi`, `sdks/csharp/bridge_csharp` | `sdks/csharp/sdkgen_csharp` | In-crate `.csproj` fixtures (`Fixtures.slnx`) + union generator & ABI probes |
| `sdk_test_swift` | `crates/swift` | `sdks/swift/rust/bridge_swift`, `sdks/swift/Sources/BamlBridge` | `sdks/swift/rust/sdkgen_swift` | Shared corpus (`swift_test`; macOS-only in nextest, `llm_functions` gated `later`) |
| `sdk_test_ruby_sorbet` | `crates/ruby_sorbet` | `crates/bridge_cffi`, `sdks/ruby/bridge_ruby` | — | Bridge loader & lifecycle tests (`bridge_tests::loader_and_lifecycle`) |

## Filtering Host-Language Tests

`cargo nextest run` does not pass extra filter flags through to inner host
runners (`pytest`, `vitest`, `go test`, `gradle`, etc.). Run `nextest` once to
generate and set up the fixture's `generated/` directory, then invoke the host
runner directly:

```bash
# Python (pytest): filter by keyword expression.
cargo nextest run -p sdk_test_python_pydantic2 function_calls::pytest
(cd sdk_tests/crates/python_pydantic2/function_calls/generated && uv run pytest -v -k optional_args)

# TypeScript (vitest): filter by test-name pattern in a single runtime.
cargo nextest run -p sdk_test_typescript function_calls::vitest_node
(cd sdk_tests/crates/typescript/function_calls/generated && pnpm exec vitest run --config vitest.node.config.ts -t optional_args)

cargo nextest run -p sdk_test_typescript_web function_calls::vitest_web
(cd sdk_tests/crates/typescript_web/function_calls/generated && pnpm exec vitest run --config vitest.web.config.ts -t optional_args)
(cd sdk_tests/crates/typescript_web/function_calls/generated && pnpm exec vitest run --config vitest.workers.config.ts -t optional_args)

# Rust (cargo test): reuse the nextest target cache and point at the local bridge_cffi cdylib
# (use libbridge_cffi.dylib on macOS, bridge_cffi.dll on Windows).
cargo nextest run -p sdk_test_rust function_calls::cargo_test
(cd sdk_tests/crates/rust/function_calls/generated && \
  CARGO_TARGET_DIR="$PWD/../../../../../target/sdk-rust-target" \
  BAML_BRIDGE_PATH="$PWD/../../../../../target/debug/libbridge_cffi.so" \
  BAML_BRIDGE_DISABLE_DOWNLOAD=true \
  cargo test --all-features test_invocation)

# Go (go test): point at the local bridge_cffi cdylib and filter with -run.
cargo nextest run -p sdk_test_go function_calls::go_test
(cd sdk_tests/crates/go/function_calls/generated && \
  CGO_ENABLED=1 \
  GOCACHE="$PWD/../../../../../target/go-build-cache" \
  GOMODCACHE="$PWD/../../../../../target/go-mod-cache" \
  BAML_BRIDGE_PATH="$PWD/../../../../../target/debug/libbridge_cffi.so" \
  go test -v ./... -run TestHostCallables)

# Java (gradle): point at the local bridge_java cdylib and filter with --tests.
cargo nextest run -p sdk_test_java function_calls::junit
(cd sdk_tests/crates/java/function_calls/generated && \
  GRADLE_USER_HOME="$PWD/../../../../../target/gradle-home" \
  BAML_BRIDGE_PATH="$PWD/../../../../../target/debug/libbridge_java.so" \
  gradle --no-daemon --console=plain test --tests '*FunctionCalls*')

# Swift (swift test, macOS): filter by test name.
cargo nextest run -p sdk_test_swift function_calls::swift_test
(cd sdk_tests/crates/swift/function_calls/generated && swift test --filter TestMain)
```

### Rust Port Gating

A Rust test file that references an unemitted symbol fails to *compile* rather
than failing at runtime, so ported Rust tests are compiled only once the
capability they exercise has landed. `generated/tests/main.rs` declares enabled
files as `#[path]` modules and lists deferred ones as `// LATER(<reason>)`
comments. The single source of truth is the `TEST_MODS` table in
`sdk_tests/codegen/src/rust.rs` — enabling a port is a one-line flip from
`Gate::Later(...)` to `Gate::Now`.

## TypeScript Runtime Selection & Web Bridge Tests

All checked-in `*.test.ts` and helper `*.ts` files live under
`sdk_tests/crates/typescript/<fixture>/customizable/`. `sdk_test_codegen` copies
that corpus into `crates/typescript/<fixture>/generated/node/` for Node and into
`crates/typescript_web/<fixture>/generated/{web,workers}/` (rewriting imports
from `@boundaryml/baml-bridge` to `@boundaryml/baml-bridge-web`) for Chromium and
Cloudflare Workers (`workerd`).

Each Vitest config sets `BAML_TEST_RUNTIME` (`"node"`, `"web"`, or `"workers"`).
Import `isTestRuntime` from the generated `./test_runtime.js` helper and use
`describe.runIf(isTestRuntime("node"))`, `describe.runIf(isTestRuntime("web"))`,
or `describe.runIf(isTestRuntime("workers"))` to gate runtime-specific coverage
within a single test file.

- Keep portable bridge semantics ungated so the same assertions run across Node,
  Chromium, and `workerd`.
- Keep runtime gates minimal and capability-specific (for example: local
  listeners and mutable host files are Node-only; mocked `globalThis.fetch` runs
  in Chromium and `workerd`; synchronous bundle reads are `workerd`-only), with
  a nearby comment naming the unavailable capability.

`sdk_test_typescript_web`'s `vitest_workers` runner executes both
`vitest.workers.config.ts` and `vitest.integration.config.ts` (which validates
real worker startup against `wrangler.jsonc` via `worker_startup.test.ts`).

For raw Web bridge boundary tests (WASM exports, package-root exports,
declaration sync, handle ownership, callable registry cleanup, call contexts,
setup errors, and sync deadlock rejection), run directly in the bridge package:

```bash
cd baml_language/sdks/typescript/bridge_typescript_web
pnpm build:debug
pnpm test:web
pnpm test:workers
```

## Callable Execution Contracts

The `callback_dispatch`, `callable_lifecycle`, and `callable_reentry` suites in
`function_calls` separate shared bridge behavior from host-language behavior.
Shared cases use canonical names and assertions across ports; language-specific
files use a `_<lang>_only` suffix (such as `_python_only` or
`_typescript_only`). Shared ports currently cover Python and TypeScript.

## Directory Structure

Shared-corpus tests have two dimensions: **fixtures** (generator-agnostic
`.baml` inputs under `fixtures/`) and **generator crates** (one Rust crate per
SDK target under `crates/`).

```text
sdk_tests/
|-- codegen/                              # sdk_test_codegen: compiles fixtures, runs sdkgen_*, stages overlays
|-- harness_runner/                       # sdk_test_harness_runner: test_suite! macros, setup_guard, fixtures::SHARED
|-- harness/
|   `-- llm_recordings/                   # replay recordings used by llm_functions
|-- fixtures/                             # generator-agnostic inputs: <fixture>/baml_src/ only
|   |-- docstrings_etc/baml_src/          # in fixtures::SHARED
|   |-- function_calls/baml_src/          # in fixtures::SHARED
|   |-- llm_functions/baml_src/           # in fixtures::SHARED
|   |-- type_shapes/baml_src/             # in fixtures::SHARED
|   |-- unsupported_only/baml_src/        # in fixtures::SHARED
|   `-- host_reflect/baml_src/            # in fixtures::SKIPPED
`-- crates/                               # one crate per SDK target (sdk_test_<generator>)
    |-- python_pydantic2/                 # shared corpus: <fixture>/{customizable/, generated/}
    |-- typescript/                       # shared corpus (Node) + canonical checked-in *.test.ts
    |-- typescript_web/                   # shared corpus (web + workers): generated/ only
    |-- rust/                             # shared corpus: generated/ is a Cargo crate gated by tests/main.rs
    |-- go/                               # shared corpus + synthetic package_edges/
    |-- java/                             # shared corpus (Gradle projects in generated/)
    |-- cpp/                              # shared corpus (CMake builds via generated/test.sh)
    |-- swift/                            # shared corpus (SwiftPM packages in generated/, macOS-only)
    |-- csharp/                           # self-contained in-crate .csproj fixtures (Fixtures.slnx)
    `-- ruby_sorbet/                      # Ruby bridge loader/lifecycle tests (test/)
```

### Naming

- **Fixture directory**: lowercase snake (`docstrings_etc`, `function_calls`,
  `llm_functions`, `type_shapes`, `unsupported_only`). The same name appears
  under `fixtures/<F>/baml_src/` and `crates/<G>/<F>/`.
- **Generator directory**: lowercase snake under `crates/`
  (`python_pydantic2`, `typescript`, `typescript_web`, `rust`, `go`, `java`,
  `cpp`, `csharp`, `swift`, `ruby_sorbet`).
- **Rust crate name**: `sdk_test_<generator>`.

## Adding a Shared Fixture

1. Create `sdk_tests/fixtures/<name>/baml_src/` and add `.baml` files only.
2. Add `"<name>"` (in sorted order) to `fixtures::SHARED` in
   `sdk_tests/harness_runner/src/fixtures.rs`.
3. Add a `fixture <name>;` row (or generator-specific syntax for Java/Swift) to
   the `test_suite! { ... }` block in **every** shared-corpus crate's
   `src/lib.rs` (`cpp`, `go`, `java`, `python_pydantic2`, `rust`, `swift`,
   `typescript`, `typescript_web`). Both `sdk_test_codegen` and each crate's
   `fixture_manifest::matches_corpus` test assert that disk, `fixtures::SHARED`,
   and every crate's `test_suite!` agree.
4. Add host-language tests under
   `sdk_tests/crates/<generator>/<name>/customizable/`:
   - For TypeScript (Node, Web, and Workers), add tests under
     `sdk_tests/crates/typescript/<name>/customizable/`.
   - For Rust, also register each test file in `TEST_MODS` in
     `sdk_tests/codegen/src/rust.rs`.
5. Verify with `cargo nextest run -p sdk_test_<generator> <name>::`.

To add a new generator target or modify codegen/overlay mechanics, see
[DEVELOPMENT.md](./DEVELOPMENT.md).
