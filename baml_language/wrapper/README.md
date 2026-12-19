# BAML Toolchain Wrapper

This directory contains the standalone BAML implementation of the `baml` toolchain wrapper (`baml_wrapper`). It resolves the active toolchain selector, installs managed `baml-cli` releases on demand, manages shared release channels, performs passive freshness checks and self-updates, and delegates CLI commands to the selected `baml-cli` with inherited stdin/stdout/stderr, signal forwarding, and exit-status preservation.

Selection, manifest validation, and installation logic are written in BAML (`baml_src/`), compiled and packed into a native executable via `baml-cli build --vm` and `baml-pack-host`.

## Building & Testing

### Local build

Build `baml-cli` and `baml-pack-host` from the repository, then run the wrapper build helper from the repository root:

```sh
cd baml_language
cargo build --locked --release -p baml_cli -p baml_pack_host
cd ..
python3 baml_language/wrapper/build \
  --cli baml_language/target/release/baml-cli \
  --pack-host baml_language/target/release/baml-pack-host \
  --output build/bin/baml \
  --no-self-update
```

Notes on `baml_language/wrapper/build`:

- On Windows, append `.exe` to `--cli`, `--pack-host`, and `--output`.
- Pass `--no-self-update` for package-manager builds; omit it to enable `baml self update` / `baml self-update`.
- For cross-target builds, pass `--target <triple> --pack-host <path-to-matching-baml-pack-host>`.
- The helper copies `baml_language/wrapper` into a temporary directory, generates `baml_src/build.baml` (self-update flag plus PostHog constants from `release.toml`), updates temporary manifest settings if requested, and invokes `baml-cli build --vm --project-dir <tmp> main --output <output>` with `BAML_CLI_ALLOW_DIRECT=1`. Checked-in source files are never modified.
- The wrapper version comes from `[package].version` in `baml.toml` and is exposed at runtime as `baml.ctx.app_version`. Bump it with `scripts/baml-wrapper-version bump (--major|--minor|--patch)`.

### Running tests

From the repository root:

```sh
python3 baml_language/wrapper_tests/run
```

This builds `baml-cli`, `baml-pack-host`, and the `wrapper-stub` example, packs both self-update variants, runs unit tests in `baml_language/wrapper`, and runs the end-to-end suite in `baml_language/wrapper_tests` against both variants. See [wrapper_tests/README.md](../wrapper_tests/README.md) for `--filter`, `--profile`, `--candidate`, and `--release-artifacts` options.

## Code Layout

- `baml_src/cli.baml` & `baml_src/clap/`: Full CLI specification and a BAML port of `clap` (lexer, `Arg`, `Command`, parser, validator, `ArgMatches`, `Error`, help). `baml_language/crates/baml_cli/tests/clap_conformance_e2e.rs` verifies parser parity with Rust `clap`; the wrapper-specific `external_subcommand_passthrough` setting is tested in `baml_src/clap/tests.baml`.
- `baml_src/entry.baml`: Entry point (`main`), top-level `dispatch`, subprocess execution (`run_toolchain` using `baml.sys.run(..., forward_signals = true)` with `BAML_CLI_ALLOW_DIRECT=1`), and internal helper dispatch (`--replace`, `__flush-wrapper-telemetry`).
- `baml_src/invocation.baml`: `WrapperInvocation` argument parsing, toolchain resolution, `status`/`list`/`use`/`update`/`version`, and child CLI launching; `ToolchainInventory`.
- `baml_src/commands.baml`: `ManagementCommand` implementations (`UseCommand`, `InstallCommand`, `UpdateCommand`, `StatusCommand`, `ListCommand`, `UninstallCommand`).
- `baml_src/selectors.baml` & `baml_src/selection.baml`: `ToolchainSelector` (`VersionSelector`, `ChannelSelector`, `PathSelector`), SemVer validation/comparison (`ManagedVersion`), and `Selection`.
- `baml_src/config.baml` & `baml_src/configuration.baml`: Manifest discovery, atomic TOML edits, local/managed executable verification, and validation (`ProjectConfiguration`, `UserConfiguration`, `ChannelState`).
- `baml_src/releases.baml` & `baml_src/install.baml`: `ReleaseStore` manifest fetching/caching, SHA-256 verification, strict archive preflight checks, locked staging/atomic swap installs, and supported target list.
- `baml_src/freshness.baml` & `baml_src/self_update.baml`: Passive channel/wrapper update checks and `WrapperUpdater` self-replacement (including Windows detached `.updater.exe --replace` handoff).
- `baml_src/error_metadata.baml` & `baml_src/errors.baml`: Error union (`WrapperFailure`) and allowlisted BCS error marker helpers.
- `baml_src/telemetry.baml` & `baml_src/telemetry_queue.baml`: Wrapper-owned PostHog session (`WrapperTelemetry`) and durable delivery queue (`TelemetryQueue`).
- `baml_src/build.baml`: Default build-time constants (overridden in the temporary build directory by `wrapper/build`).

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

`baml toolchain use <selector>` writes to the manifest that currently sets `[toolchain]`; if none does, it writes to `baml.workspace.toml` in a workspace or the closest `baml.toml` otherwise. `baml toolchain use -g|--global <selector>` updates `$BAML_HOME/config.toml`.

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

## Telemetry & BCS Recording

The wrapper has two independent telemetry paths: BCS runtime recording (configured in `baml.toml`) and wrapper-owned PostHog usage events (configured in `release.toml`).

### BCS runtime recording

`baml.toml` configures `[telemetry.build]` with `http_bodies = false`, `on_initial_telemetry_failure = "ignore"`, `embed_telemetry_api_key_from_env_var = "BAML_WRAPPER_BOUNDARY_API_KEY"`, and identity env var bindings (`BAML_TELEMETRY`, `BOUNDARY_API_KEY`, `BOUNDARY_PROJECT`). Caller-supplied destination variables (`BOUNDARY_API_KEY`, `BOUNDARY_PROJECT`, `BOUNDARY_API_URL`) override embedded settings.

Captured span boundaries are restricted to avoid recording arguments, paths, or error messages:

| Boundary | Captured values |
| --- | --- |
| `dispatch`, `WrapperInvocation.parse`, `management_command`, `selection_impl`, management `preflight` / `execute`, `ensure_installed`, `run_cli_version`, freshness / refresh, `WrapperUpdater.update` | Span outcomes only (`inputs = false, output = false, error = false`). |
| `run_toolchain` | Returned `baml.sys.ProcessExit { exit_code, signal }` only; no binary path, arguments, or child stdio. |
| `user.wrapper_error` | Parameterless marker adding only the three allowlisted metadata keys below. |

Error marker metadata schema (`baml_src/error_metadata.baml`):

| Metadata key | Allowed values |
| --- | --- |
| `wrapper.error.stage` | `dispatch`, `parse`, `management_command`, `preflight`, `execute`, `selection`, `acquisition`, `status_acquisition`, `freshness`, `refresh`, `version`, `self_update`, `child_launch` |
| `wrapper.error.category` | `usage`, `invalid_selection`, `project_not_found`, `configuration`, `io`, `timeout`, `invalid_argument`, `other` |
| `wrapper.error.disposition` | `propagated`, `recovered`, `terminal` |

- `wrapper_error_category` inspects only error types via a hidden call; unrecognized types map to `other`. Error fields, messages, argv, paths, and response bodies are never copied into context or snapshots.
- `user.dispatch` attaches `context_metadata['command']` using `WrapperCli.command_name(args)` (e.g., `baml`, `baml check`, `baml toolchain use`, `baml self update`); flags, values, and unknown commands do not appear. Internal helpers clear the command label.
- Nonzero child exits and signals are captured in `ProcessExit` and do not emit `user.wrapper_error`. Recovered failures (version, status acquisition, passive freshness/refresh) remain visible even when the process succeeds.

To record and query locally in isolation:

```sh
DO_NOT_TRACK=1 BOUNDARY_API_KEY=local BAML_TELEMETRY=medium BAML_HOME=/tmp/wrapper-home/.baml \
  /path/to/baml toolchain list

DO_NOT_TRACK=1 BOUNDARY_API_KEY=local /path/to/baml-cli local recordings query \
  --project-dir /tmp/wrapper-home --output-format json \
  "SELECT s.context_metadata['command'] AS command, p.status, COUNT(*) AS invocations
   FROM spans s JOIN processes p ON s.process_id = p.process_id
   WHERE s.span_name = 'user.dispatch'
   GROUP BY s.context_metadata['command'], p.status"
```

Join `user.dispatch` (or `user.wrapper_error`) to `processes` on `process_id` to obtain the final invocation outcome without duplicating counts across descendant spans.

### PostHog usage telemetry

- Each non-helper invocation records a canonical command event (`client: "baml-in-baml"`, `schema_version: 2`) plus coarse auxiliary events (`wrapper_resolution`, `wrapper_install`, `wrapper_selection`, `wrapper_update`, `wrapper_self_update`, `wrapper_unhandled_error`) without raw selectors, paths, flags, or error strings.
- State and queued JSONL files live under `$BAML_HOME/wrapper-telemetry.toml` and `$BAML_HOME/wrapper-telemetry/`.
- Delivery runs exclusively in a detached `__flush-wrapper-telemetry` helper (on Windows self-update, launched from the `.updater.exe` copy so the replacement target is not held open).
- Opt-out via `DO_NOT_TRACK`, `$BAML_HOME/wrapper-telemetry.toml` (`enabled = false`), or `$BAML_HOME/telemetry.toml` (`enabled = false`) suppresses both collection and delivery.
- See [TELEMETRY.md](../../TELEMETRY.md) for general telemetry fields and opt-out behavior.

## Release Packaging

`.github/workflows/build2-baml-wrapper.reusable.yaml` runs `scripts/baml-pack-wrapper-release` in the `infisical-github-baml-language-release` GitHub environment using three secrets:

- `BAML_WRAPPER_BOUNDARY_API_KEY`
- `BAML_WRAPPER_BCS_PROJECT`
- `BAML_WRAPPER_BCS_ENVIRONMENT`

For every wrapper target and variant in `release/platforms.json`, `scripts/baml-pack-wrapper-release`:

1. Verifies that the requested release version matches `[package].version` in `baml_language/wrapper/baml.toml`.
2. Calls `baml_language/wrapper/build` with `--embed-telemetry`, `--telemetry-project`, and `--telemetry-environment` (writing `[boundary].project` and `[telemetry.build].embed_telemetry_env` in the temporary manifest). During `baml-cli build --vm`, BCS verifies the API key via read-only `POST /v1/auth/verify` with `{"fullResponse":true}` against the owning org/project and exclusive write environment before embedding it.
3. Archives the canonical `baml-wrapper[-no-self-update]-<version>-<target>` assets into the `wrapper-baml` Actions artifact and validates archive contents plus Linux ELF `PT_LOAD` segment layout.
4. Gates publishing on `wrapper_tests` (which sets `BOUNDARY_API_KEY=local` and `DO_NOT_TRACK=1` when exercising release candidates).
