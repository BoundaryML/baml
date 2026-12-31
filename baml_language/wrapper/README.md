# BAML Toolchain Wrapper

This directory contains the standalone BAML implementation of the `baml` toolchain wrapper (`baml_wrapper`). It resolves the active toolchain selector, installs managed `baml-cli` releases on demand, manages shared release channels (`canary` and `nightly`), performs passive freshness checks and self-updates, and launches the selected `baml-cli` with inherited stdin/stdout/stderr, normal platform signal delivery, and exit-status preservation.

Selection, manifest validation, installation, freshness, and telemetry logic are written in BAML (`baml_src/`) and compiled into a native executable via `baml-cli build`.

## Building & Testing

### Local build

Build `baml-cli` together with the native static runtime and standard library archives (`bex2_runtime` and `std_*`), then run `baml_language/wrapper/build` from the repository root:

```sh
cd baml_language
cargo build --locked --release -p baml_cli --bin baml-cli
cargo build --locked --release \
  -p bex2_runtime -p bex2_boundary -p baml_native_compiler \
  -p std_core -p std_env -p std_io -p std_sys -p std_process \
  -p std_fs -p std_net -p std_http -p std_ws -p std_json \
  -p std_time -p std_random -p std_regex -p std_crypto \
  -p std_csv -p std_toml -p std_url -p std_yaml -p std_glob \
  -p std_archive -p std_sap \
  --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library
cd ..
python3 baml_language/wrapper/build \
  --cli baml_language/target/release/baml-cli \
  --output build/bin/baml \
  --no-self-update
```

Notes on `baml_language/wrapper/build`:

- On Windows, append `.exe` to `--cli` and `--output`.
- Pass `--no-self-update` for package-manager builds; omit it to enable `baml self update` / `baml self-update`.
- For cross-target builds, pass `--target <triple>` (with the corresponding target libraries available under the toolchain's `lib/<triple>` directory).
- The helper copies `baml_language/wrapper` into a temporary directory, generates `baml_src/build.baml` (`self_update_enabled()`, `telemetry_api_key()`, `telemetry_default_host()` from `release.toml`, and `wrapper_version()` from `[package].version` in `baml.toml`), updates temporary manifest telemetry fields when `--embed-telemetry` options are given, and invokes `baml-cli build --project-dir <tmp> main --output <output>` with `BAML_CLI_ALLOW_DIRECT=1`. Checked-in source files are never modified.
- The wrapper version lives in `[package].version` in `baml.toml`. Inspect or bump it with `scripts/baml-wrapper-version show|check|bump (--major|--minor|--patch)`.

### Running tests

From the repository root:

```sh
python3 baml_language/wrapper_tests/run
```

This builds `baml-cli`, the `wrapper-stub` example, and the native runtime/stdlib libraries, compiles both self-update variants, runs unit tests in `baml_language/wrapper`, and runs the end-to-end suite in `baml_language/wrapper_tests` against both variants. See [wrapper_tests/README.md](../wrapper_tests/README.md) for `--filter`, `--profile`, `--candidate`, `--target`, `--no-build`, and `--release-artifacts` options.

## Code Layout

- `baml_src/cli.baml` & `baml_src/clap/`: Full CLI specification and a BAML port of `clap` (lexer, `Arg`, `Command`, parser, validator, `ArgMatches`, `Error`, help). `baml_language/crates/baml_cli/tests/clap_conformance_e2e.rs` verifies parser parity with Rust `clap`; the wrapper-specific `external_subcommand_passthrough` setting is tested in `baml_src/clap/tests.baml`, and wrapper CLI/version tests live in `baml_src/cli_tests.baml` and `baml_src/version_tests.baml`.
- `baml_src/entry.baml`: Entry point (`main`), top-level `dispatch`, subprocess execution (`run_toolchain` calling `baml.sys.run` with `BAML_CLI_ALLOW_DIRECT=1`), and internal helper dispatch (`--replace`, `__flush-wrapper-telemetry`).
- `baml_src/invocation.baml`: `WrapperInvocation` argument parsing, toolchain resolution, `use`/`update`/`status`/`list`/`version`, child CLI launching, and `ToolchainInventory`.
- `baml_src/commands.baml`: `ManagementCommand` implementations (`UseCommand`, `InstallCommand`, `UpdateCommand`, `StatusCommand`, `ListCommand`, `UninstallCommand`).
- `baml_src/selectors.baml` & `baml_src/selection.baml`: `ToolchainSelector` (`VersionSelector`, `ChannelSelector`, `PathSelector`), SemVer validation/comparison (`ManagedVersion`), and `Selection`.
- `baml_src/config.baml` & `baml_src/configuration.baml`: Manifest discovery, atomic TOML edits, local/managed executable verification, and validation (`ProjectConfiguration`, `UserConfiguration`, `ChannelState`).
- `baml_src/releases.baml` & `baml_src/install.baml`: `ReleaseStore` manifest fetching/caching, SHA-256 verification, archive preflight checks, locked staging/atomic swap installs, and `SUPPORTED_TARGETS`.
- `baml_src/freshness.baml` & `baml_src/self_update.baml`: Passive channel/wrapper freshness checks and `WrapperUpdater` self-replacement (including Windows detached `.updater.exe --replace` handoff).
- `baml_src/error_metadata.baml` & `baml_src/errors.baml`: Recoverable error union (`WrapperFailure`), closed error-classification schema (`WrapperErrorStage`, `WrapperErrorCategory`, `WrapperErrorDisposition`), and `wrapper_error_category` / `record_wrapper_error`.
- `baml_src/telemetry.baml` & `baml_src/telemetry_queue.baml`: Wrapper-owned PostHog session (`WrapperTelemetry`) and durable delivery queue (`TelemetryQueue`).
- `baml_src/build.baml`: Default build-time constants (overridden in the temporary build directory by `baml_language/wrapper/build`).

## CLI & Toolchain Behavior

### Command routing & global options

- Wrapper-owned commands: `toolchain`, `self update`, and `self-update`.
- Global wrapper options accepted before or after subcommands: `--project-dir <path>` and `--output-format <text|json>`.
- Other value-taking CLI global options (`--output-preset`, `--color`, `--hyperlinks`, `--diagnostic-format`) are declared hidden in `cli.baml` so the wrapper can locate the command token that follows them.
- All other commands (including unknown commands and non-wrapper `help <cmd>`) are forwarded unchanged to the selected `baml-cli` with the wrapper's working directory untouched. Tokens after `--` are passed through untouched.
- `--project-dir` is resolved relative to the shell working directory for toolchain selection and forwarded unchanged to `baml-cli`.
- Root help and wrapper-command help work without an installed toolchain.
- `-V` / `--version` prints the wrapper version, attempts to install an absent managed CLI, and invokes it with the original version flag. If selection, installation, verification, or launch fails, the wrapper prints a warning and exits `0`; when the CLI runs, its exit code is preserved.

### Toolchain selection precedence

1. `BAML_TOOLCHAIN` environment variable (relative paths resolve against the invocation directory).
2. `[toolchain]` in the closest `baml.toml` walking up from `--project-dir` / cwd (stopping at `$HOME`), or the enclosing `baml.workspace.toml` if the package manifest sets no `[toolchain]` (relative paths resolve against the manifest directory).
3. `[default].selector` in `$BAML_HOME/config.toml` (relative paths resolve against the invocation directory).
4. Fallback: `canary`.

`baml toolchain use <selector>` updates the manifest that currently sets `[toolchain]`; if none does, it updates `baml.workspace.toml` in a workspace or the closest `baml.toml` otherwise. `baml toolchain use -g|--global <selector>` updates `$BAML_HOME/config.toml`.

### Toolchain management commands

- `toolchain use [-g|--global] <selector>`: Validates and installs the requested target (without installing the previous active selection), updates the manifest or user config atomically, and reports the new and previous selectors.
- `toolchain install [selector] [--force]`: Without a selector, installs the active resolved selection (preserving a recorded channel version rather than advancing it). With a selector, installs only that target. Local paths have nothing to install. `--force` replaces an existing or damaged installation.
- `toolchain update`: Advances the resolved machine channel (`canary` or `nightly`) to the latest remote release and updates `$BAML_HOME/state.toml`. Exact versions and local paths do not advance automatically.
- `toolchain status [--install] [--output-format json]`: Reports the active selection and remote available releases (never advances a recorded channel). Without `--install`, an absent managed executable is installed once on a best-effort basis with a warning on acquisition failure; `--install` makes acquisition failure fatal. Local-path toolchains return `version: null` and skip remote checks.
- `toolchain list [--output-format json]`: Reads local selectors, recorded channel mappings, and `$BAML_HOME/toolchains/` without network access or installation.
- `toolchain uninstall <version>`: Removes an installed exact version directory while preserving selectors and channel mappings.

Example `baml toolchain status --output-format json` payload (consumers should tolerate additional fields in future schema-compatible updates):

```json
{
  "schema_version": 1,
  "selector": "nightly",
  "version": "0.23.1-nightly.20261026.a",
  "source": "/work/project/baml.toml",
  "wrapper_path": "/home/user/.baml/bin/baml",
  "toolchain_path": "/home/user/.baml/toolchains/0.23.1-nightly.20261026.a/bin/baml-cli",
  "managed": true,
  "installed": true,
  "available_releases": { "nightly": "0.23.1-nightly.20261026.a" }
}
```

### Passive freshness checks & self-update

- During normal CLI launches, the wrapper checks cached metadata and spawns background refreshes with a 5-second timeout and 24-hour per-source throttle (including failures).
- Channel launches check the active channel manifest; all normal CLI launches also check `/manifest/v1/wrapper.json` using SemVer precedence (ignoring build metadata) and print `info: BAML wrapper <latest> is now available (currently <current>) - ...` at most once per launch.
- Setting `[update] auto_check = false` in `$BAML_HOME/config.toml` disables background refreshes while still displaying notices justified by cached metadata.
- Root help, version reporting, management commands, and internal helpers skip passive checks.
- Standalone builds update in place via `baml self update` / `baml self-update` (on Windows, via a detached `.updater.exe --replace` copy). Package-manager builds (`--no-self-update`) exit with package-manager upgrade instructions (Homebrew on macOS, WinGet on Windows, AUR/package manager on Linux).

## Telemetry

### PostHog usage telemetry

- Ingestion settings are read from `release.toml` and generated into `baml_src/build.baml` by `baml_language/wrapper/build` (direct development runs leave `telemetry_api_key()` empty).
- Each non-helper invocation records a canonical command event (`client: "baml-in-baml"`, `schema_version: 2`, e.g., `baml`, `baml check`, `baml toolchain use`, `baml self update`) plus coarse auxiliary events (`wrapper_resolution`, `wrapper_install`, `wrapper_selection`, `wrapper_update`, `wrapper_self_update`, `wrapper_unhandled_error`) without raw selectors, paths, flags, or error strings.
- State and queued JSONL files live under `$BAML_HOME/wrapper-telemetry.toml` and `$BAML_HOME/wrapper-telemetry/`.
- Delivery runs exclusively in a detached `__flush-wrapper-telemetry` helper (on Windows self-update, launched from the `.updater.exe` copy so the replacement target is not held open).
- Opt-out via `DO_NOT_TRACK`, `$BAML_HOME/wrapper-telemetry.toml` (`enabled = false`), or `$BAML_HOME/telemetry.toml` (`enabled = false`) suppresses both collection and delivery.
- See [TELEMETRY.md](../../TELEMETRY.md) for general telemetry fields and opt-out behavior.

### BCS manifest configuration & error classification

- `baml.toml` configures `[boundary].project = "boundary/baml-wrapper"` and `[telemetry.build]` (`http_bodies = false`, `on_initial_telemetry_failure = "ignore"`, `embed_telemetry_env = "Production"`, `embed_telemetry_api_key_from_env_var = "BAML_WRAPPER_BOUNDARY_API_KEY"`, and identity `[telemetry.build.env_var_names]` for `BAML_TELEMETRY`, `BOUNDARY_API_KEY`, and `BOUNDARY_PROJECT`).
- `baml_src/error_metadata.baml` defines the closed error-classification schema (`WrapperErrorStage`, `WrapperErrorCategory`, `WrapperErrorDisposition`) and `wrapper_error_category`, which maps known error types without reading error messages, paths, or arguments.
- Note: native `baml-cli build` does not yet support `--embed-telemetry` (rejected during CLI validation), and the wrapper's VM-era `$trace` span annotations were removed during the migration to the native runtime.

## Release Packaging

`.github/workflows/build2-baml-wrapper.reusable.yaml` runs `scripts/baml-pack-wrapper-release` in the `infisical-github-baml-language-release` GitHub environment using three secrets:

- `BAML_WRAPPER_BOUNDARY_API_KEY`
- `BAML_WRAPPER_BCS_PROJECT`
- `BAML_WRAPPER_BCS_ENVIRONMENT`

For every wrapper target and variant in `release/platforms.json`, `scripts/baml-pack-wrapper-release`:

1. Verifies that `--version` matches `[package].version` in `baml_language/wrapper/baml.toml`.
2. Calls `baml_language/wrapper/build` using the unpacked Linux `baml-cli` from the run's toolchain artifacts with `--target`, `--embed-telemetry`, `--telemetry-project`, and `--telemetry-environment` (writing `[boundary].project` and `[telemetry.build].embed_telemetry_env` in the temporary manifest), plus `--no-self-update` for package-manager variants.
3. Archives `bin/baml` (or `bin/baml.exe`) and `LICENSE` into `baml-wrapper[-no-self-update]-<version>-<target>.{tar.gz,zip}` in the `wrapper-baml` Actions artifact, validates archive completeness, and verifies Linux 64-bit ELF `PT_LOAD` segment layout.
4. Release tests exercise the uploaded archives via `python3 baml_language/wrapper_tests/run --release-artifacts ...` (setting `BOUNDARY_API_KEY=local` and `DO_NOT_TRACK=1`).
