# BAML Wrapper End-to-End Tests

The wrapper test suite is written in BAML and validates the BAML wrapper (`baml_language/wrapper`) end to end. Each test runs real compiled wrapper executables in an isolated temporary home directory against an independently compiled, configurable `baml-cli` stub (`wrapper-stub` example in `baml_cli`) and a loopback HTTP server (`fixture.py`) serving real release manifests and archives. The Python fixture helper only prepares OS resources and serves HTTP requests; it never invokes the wrapper or installs a managed toolchain on a test's behalf.

## Running Tests

Run from the repository root:

```bash
python3 baml_language/wrapper_tests/run
```

By default, `run`:
1. Builds `baml-cli`, `examples/wrapper-stub`, and the native runtime/stdlib crates (`bex2_runtime`, `bex2_boundary`, `baml_native_compiler`, and `std_*`) via Cargo.
2. Builds both self-update variants (`baml` and `baml-no-self-update`) using `baml_language/wrapper/build` (which invokes `baml-cli build`).
3. Runs the wrapper's own BAML unit tests (`baml-cli test --project-dir baml_language/wrapper`) unless `--release-artifacts` or `--filter` is set.
4. Runs `baml-cli test --project-dir baml_language/wrapper_tests --max-concurrency 1` separately for each candidate (passing `WRAPPER_CANDIDATE` in the environment), emits explicit `SKIP` diagnostics for unsupported capabilities, and exits nonzero if unit tests or any candidate fail.

Common options:

- **Filter tests:** `--filter "toolchain selection"` runs the selection testset; `--filter "checksum"` matches checksum tests. `--filter` is forwarded to `baml-cli test --include`.
- **CI profile:** `--profile ci` runs the curated high-value contract suite defined under `[test.profiles.ci]` in `baml.toml`. Omit `--profile` to include exhaustive permutations and network deadline tests.
- **Cross-target build:** `--target <triple>` cross-builds the native runtime/stdlib crates (when `<triple>` differs from the `rustc` host and `--release-artifacts` is unset) and builds the wrapper binaries for `<triple>` while retaining a native `baml-cli` compiler/test runtime.
- **Prebuilt candidates:** Pass `--no-build` with one or more `--candidate` JSON specs (skips Cargo builds and reuses already-built `baml-cli` and `examples/wrapper-stub` in `baml_language/target/debug/`):

```bash
python3 baml_language/wrapper_tests/run \
  --no-build \
  --candidate '{"label":"baml","command":["/absolute/path/to/baml"],"self_update":true,"posthog":true}'
```

Repeat `--candidate` to compare multiple binaries, or supply a command prefix in `command`. Optional fields are `"version"` (string) and `"posthog"` (bool, required to run PostHog telemetry tests).

## CI and Release Gates

CI (`.github/workflows/wrapper-tests.reusable.yaml`, invoked by `ci.yaml` and `release-baml-language.yml`) runs:

```bash
python baml_language/wrapper_tests/run --target x86_64-unknown-linux-gnu --profile ci
```

The gate runs on `blacksmith-16vcpu-ubuntu-2404` with a 10-minute job timeout against both self-update variants (`baml` and `baml-no-self-update`). Other target platforms are omitted from the test gate to keep runtime under ten minutes, while release artifact production still follows every platform in `release/platforms.json`.

Release gates add `--release-artifacts <dir> --target <triple> --wrapper-version <version>` (mutually exclusive with `--candidate`). `release_artifacts.py` requires every variant listed for that target in `release/platforms.json`, extracts `bin/baml` (or `bin/baml.exe`) unchanged from the canonical `baml-wrapper[-no-self-update]-<version>-<triple>.(tar.gz|zip)` archives, and fails on missing or ambiguous archives. `baml-cli`, `wrapper-stub`, and the native runtime/stdlib crates for running `baml-cli test` are still built independently.

## Suite Layout and Adding Tests

Behavior tests live under `baml_src/`, each grouping related cases into a named `testset`:

- `selection.baml` (`toolchain selection`) — selector precedence, project/workspace discovery, `--project-dir` handling
- `local_paths.baml` (`local toolchain paths`) — relative, home, spaces/unicode, and missing local binary paths
- `installation.baml` (`toolchain installation`) — bootstrapping, offline launches, archive/checksum safety, retries, concurrent installs
- `management.baml` (`toolchain management`) — `use`, `install`, `update`, `uninstall`, `list`, selection preservation
- `configuration.baml` (`configuration validation`) — config/manifest validation, permission and concurrent-edit preservation
- `resolution.baml` (`toolchain status`) — `toolchain status`, JSON output, global output-format validation, usage errors
- `delegation.baml` (`CLI delegation`) — argument forwarding, binary stdio, exit codes, cwd, `BAML_CLI_ALLOW_DIRECT`, help handling
- `version.baml` (`version reporting`) — `--version` reporting and fail-open behavior
- `freshness.baml` (`passive update checks`) — passive toolchain channel freshness warnings and caching
- `wrapper_freshness.baml` (`wrapper update checks`) — passive wrapper update notifications
- `self_update.baml` (`wrapper self update`) — wrapper replacement on fixture copies and no-self-update package-manager guidance
- `telemetry.baml` (`wrapper telemetry`) — PostHog events, opt-out, privacy, retries, queue recovery, lock contention, deadlines

Shared fixture orchestration, candidate parsing, capability checks, and assertions live in `baml_src/harness/harness.baml`; shared constants live in `baml_src/constants.baml`.

To add coverage, add a descriptive `test` block to the appropriate `testset`. Each test starts its own isolated fixture and registers cleanup with `defer`:

```baml
testset "toolchain selection" {
    own candidate = root.harness.Candidate.from_environment();

    test "project version overrides global default" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(NEXT_VERSION);

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }
}
```

This test appears as `root::toolchain selection::project version overrides global default` in `baml test --list` and failure output, and can be selected directly via `--filter "project version overrides global default"` or with its group via `--filter "toolchain selection"`.

## Fixture Baseline

Each `root.harness.Fixture.start()` creates a clean temporary directory with:

- Working directory `project/` containing an unpinned `project/baml.toml`.
- Global default `0.11.0` with `auto_check = false` in `baml/config.toml`.
- Pre-installed managed stub toolchains for `0.11.0`, `0.12.0`, and `0.13.0`, plus matching release manifests and archives served over loopback HTTP (`BAML_MANIFEST_BASE_URL`).
- Channel state in `baml/state.toml` recording `canary` at `0.11.0` and `nightly` at `0.12.0`.
- Local stubs identifying themselves as `project-local-toolchain` (`project/build`, `home/build`, `project/space ünicode`) and `working-directory-toolchain` (`project/nested/deep/build`, `outside/build`).

Tests mutate this baseline explicitly before invoking a candidate. Delegation assertions (`fixture.check(...)`) verify the new invocation record in `invocations.jsonl`, stub identity, forwarded argument array, cwd, `BAML_CLI_ALLOW_DIRECT=1`, and unchanged `BAML_HOME`/`BAML_TOOLCHAIN`.

## Capability Gating

Tests gate platform- or build-specific behavior with `candidate.supports([...])` in the enclosing `testset` using `root.harness.Capability`:

- `SelfUpdate` / `NoSelfUpdate` — selects tests according to the candidate's `self_update` flag; replacement tests always operate on a fixture copy of the wrapper binary.
- `Posthog` — enabled when the candidate sets `"posthog": true` (default for built and release-staged candidates).
- `Windows` — Windows path, suffix, and replacement behavior.
- `Symlinks` — skipped on Windows where symlink creation requires Developer Mode or elevated privileges.
- `PosixPermissions` — skipped on Windows.

Unsupported tests are excluded during discovery with a `SKIP <label>: <reason>` diagnostic, so pass counts include only tests that actually ran. Unsupported-host target diagnostics are covered by unit tests in `baml_language/crates/baml_release/src/lib.rs`, since release candidates are built only for supported hosts.

## Telemetry Isolation

- The repository root `.envrc` sets `DO_NOT_TRACK=1` and re-enforces it in CI after machine-specific settings load.
- `environment.py` (used by `run` and `fixture.py`) and `.github/workflows/wrapper-tests.reusable.yaml` strip inherited `BOUNDARY_*` variables and set `BOUNDARY_API_KEY=local`, `DO_NOT_TRACK=1`, and `BAML_WRAPPER_BCS_TELEMETRY=off`, ensuring locally built and release-archive binaries record locally instead of uploading to production.
- PostHog tests opt in explicitly (`DO_NOT_TRACK=0`) while directing `BAML_WRAPPER_TELEMETRY_HOST` to the fixture's loopback capture server (`BAML_MANIFEST_BASE_URL`), leaving BCS cloud uploads redirected locally.

## Known Contract Gaps (`failure_intended`)

Known failures use `with root.harness.failure_intended("recorded failure message")` on individual tests (with optional `enabled` and `strict` flags). When a test fails with the recorded message, the runner prints `XFAIL (intended): ...` and treats it as an expected failure. With default `strict = true`, an unexpected pass fails the test so fixed gaps must be converted back to normal assertions. Fixture errors and unrelated failures always fail.
