# Environment variables

## Naming

- `BAML_*` for user-facing settings.
- `DEV_BAML_<COMPONENT>_*` for dev-only knobs. Users never need these.
- Standard variables (`NO_COLOR`, `DO_NOT_TRACK`, `AWS_*`, etc.) keep their own names.
- Prefer a CLI flag. Add an environment variable only when it must be set before user code runs (such as shared-library loading) or when tools spawning the CLI need it.
- In Rust crates, read environment variables through `baml_env` (enforced by Clippy in `baml_language/clippy.toml`).
- Booleans: `1/true/yes/on` or `0/false/no/off`, case-insensitive, with surrounding whitespace ignored. Empty means unset. An invalid value is an error.
- Precedence: CLI flag, then environment variable, then project config, then default.

## Where state lives

BAML files live under `BAML_HOME` (default `~/.baml`, falling back to `.baml` when no home directory is available). Following the [AWS login-cache pattern](https://docs.aws.amazon.com/sdkref/latest/guide/feature-login-credentials.html), each Boundary API endpoint has a JSON login file at `login/cache/<sha256-of-canonical-endpoint>.json`, shared by the native CLI, SDKs, and built hosts. It stores the persistent session credential and caller profile; temporary access tokens remain in process memory. Login writes atomically, and logout removes the file after attempting server revocation.

Login files are plaintext and private to the OS user: directory `0700` and file `0600` on Unix, owner-only ACLs on Windows. Other processes running as the same OS user can read them. Missing files mean no saved login; unreadable or malformed files produce an error naming the path.

Windows keeps an empty `login/cache/<endpoint-hash>.lock` beside each credential file to coordinate reads, atomic replacements, and logout across processes. It contains no credentials and remains after logout; no lock is held during network requests.

```text
~/.baml/
├── config.toml, state.toml       wrapper configuration and channel state
├── login/cache/                  shared Boundary login cache
│   └── <endpoint-hash>.json       saved login for one endpoint
├── telemetry.toml                CLI analytics opt-out (also read by the wrapper)
├── telemetry/                    CLI analytics event queue
├── wrapper-telemetry.toml        wrapper analytics opt-out
├── wrapper-telemetry/            wrapper analytics event queue
├── skill_check/                  coding-agent skill-check state
├── toolchains/<version>/         installed baml-cli, native/WASM libs (lib/<target>/), and Rust SDK (rust/)
└── manifest-cache/               cached release manifests
```

## Variables

| Variable | What it does |
|---|---|
| `BAML_HOME` | Relocate all BAML state (CI workspace, container, read-only home). Default `~/.baml` (falling back to `.baml`). |
| `BAML_TOOLCHAIN` | Which toolchain `baml` runs: a channel (`canary`, `nightly`), an exact release version, or a path to a local `baml-cli`. Default `canary`. |
| `BAML_MANIFEST_BASE_URL` | Release manifest mirror used by the wrapper and `baml-cli`. Default `https://pkg.boundaryml.com/manifest/v1`. |
| `BAML_LOG` | Level for `log.*` output: `off`, `error`, `warn`, `info`, `debug`, `trace`. Default `info`. For `baml run` and `baml test`, `--log` overrides it. Built native executables read `BAML_LOG` at runtime (writing to stderr unless `BAML_LOG_STREAM=stdout`); programs built with `--wasm` ignore it and use `info`. |
| `BAML_TELEMETRY` | Runtime tracing level: `low`, `medium` (default), `high`. Publishers can rename it via `[telemetry.build.env_var_names]` (built programs) or `[telemetry.bridge.env_var_names]` (generated SDKs). |
| `BOUNDARY_API_URL` | Boundary API gateway for login, cloud queries, and telemetry. Overrides `[boundary].api_url`; default `https://api.prod.bcs.boundaryml.com`. |
| `BOUNDARY_CLOUD_SERVICES_URL` | Boundary control plane for `baml cloud` commands managing organizations, projects, environments, members, usage, and dashboards. Not settable in `baml.toml`. Defaults to `https://services.cloud.boundaryml.com` with the default API gateway; required with any other API gateway. |
| `BOUNDARY_STUDIO_URL` | Boundary Studio web console linked by `baml cloud` (such as the URL printed by `baml cloud dashboards create`). Defaults to `https://cloud.boundaryml.com` with the default API gateway; with any other API gateway, no links are printed unless this is set. |
| `BOUNDARY_API_KEY` | Non-interactive Boundary credential for cloud queries and telemetry. Takes precedence over saved user login. The sentinel `local` selects local recordings instead of cloud uploads when the artifact permits this binding. Renameable via `[telemetry.build.env_var_names]` or `[telemetry.bridge.env_var_names]`. |
| `BOUNDARY_PROJECT` | Cloud target as `org_handle/project_name`. Overrides `[boundary].project`; `baml cloud --project` takes precedence. Renameable via `[telemetry.build.env_var_names]` or `[telemetry.bridge.env_var_names]`. |
| `BAML_CLI_ALLOW_DIRECT` | Boolean. Hides the "don't run `baml-cli` directly" warning. Set by the wrapper. |
| `BAML_AWS_CREDENTIAL_PROCESS` | Boolean, off by default. Allows running an AWS profile's `credential_process` outside BAML's IO sandbox. |
| `BAML_UNSAFE_COMPILATION` | Boolean, off by default. When on, turns internal MIR verification errors into warnings and continues compiling (the named function may return wrong results or crash). Unlike other booleans, an invalid value leaves it off. |

## Memory

Runtime scheduler and heap controls for native executables/libraries (`bex2_scheduler`, `bex2_heap`) and Node.js WebAssembly runners (`bex2_wasm`):

| Variable | What it does |
|---|---|
| `BAML_WORKERS` | Number of scheduler worker threads (`1` to `64`). Default: `available_parallelism().clamp(1, 64)`. |
| `BAML_TASK_STACK_KB` | Usable stack size in KiB for spawned tasks (page-aligned, minimum `64 KiB`). |
| `BAML_FINALIZER_SHUTDOWN_TIMEOUT_MS` | Timeout in milliseconds for draining `baml.Cleanup` finalizers on shutdown. Default `5000`. |
| `BAML_WASM_MAX_HEAP` | Maximum WebAssembly linear-memory heap size in bytes (read by the `bex2_wasm` Node.js runner). |

Manifest validation in `btel_settings` still reserves `BAML_GC_GROWTH` and `BAML_GC_MIN_GROWTH` under `[build.env_var_names]` (and rejects `[telemetry.bridge.gc]` or renaming `[telemetry.bridge.env_var_names]` to those names), though the current `bex2_heap` collector does not read `BAML_GC_GROWTH` or `BAML_GC_MIN_GROWTH` at runtime. `[build.gc]` and `[build.env_var_names]` in `baml.toml` have no effect.

## Native and WebAssembly build overrides

Used by `baml build`, `baml run`, and `baml test` when locating toolchains, prebuilt runtimes, linkers, and `--shared` library exports:

| Variable | What it does |
|---|---|
| `BAML_TOOLCHAIN_DIR` | Override the toolchain root used to locate native/WASM libraries, the Rust SDK, and bundled `baml-lld`. |
| `BAML_RUNTIME_LIB`, `BAML_BOUNDARY_LIB`, `BAML_NATIVE_COMPILER_LIB`, `BAML_NATIVE_STD_LIB_DIR` | Override the prebuilt native runtime (`bex2_runtime`), shared-library boundary (`bex2_boundary`), native compiler (`baml_native_compiler`), and native stdlib archives. |
| `BAML_WASM_RUNTIME_LIB`, `BAML_WASM_STD_LIB_DIR`, `BAML_WASM_COMPILER` | Override the `wasm32-unknown-unknown` runtime archive, stdlib directory, and `baml_wasm_compiler.wasm` sidecar (`BAML_WASM_COMPILER` is also read by generated Node.js WASM launchers). |
| `BAML_RUST_SDK_DIR` | Override the `baml_native_rt` Rust SDK directory. |
| `BAML_LLD`, `BAML_SYSROOT`, `BAML_RUSTC`, `BAML_CC` | Override the linker, sysroot, `rustc`, and C compiler used for native linking and Rust builds. `BAML_CC` replaces `baml-lld` and its sysroot; see [docs/native-toolchain.md](docs/native-toolchain.md#which-linker-a-build-uses). |
| `BAML_BOUNDARY_EXPORT_PACKAGES` | Override which non-root packages `baml build --shared` exports: `none`, `all`, or a comma-separated list of qualified prefixes (default `baml.spawn.CancelToken`). Overridden by `--export-packages`. |

## Bridges

Generated SDKs (`baml bridge`) exist for Go, Python, Rust, and TypeScript. Each loads the program's compiled native shared library (`baml build --shared`):

| Variable | What it does |
|---|---|
| `BAML_NATIVE_LIBRARY` | Path to the compiled program shared library in Python and TypeScript generated SDKs (overrides the default library next to the package). |
| `BAML_LIBRARY` | Path to the compiled program shared library in Go generated SDKs (`baml-go/bamllib`). |
| `<LIB_NAME>_LIBRARY` | Path to the compiled program shared library in Rust generated SDKs, where `<LIB_NAME>` is the uppercase generated library stem (for example, `BAML_SDK_LIBRARY`). |
| `BAML_NATIVE_NO_CFFI` | When non-empty in Python generated SDKs, forces the `ctypes` loader instead of CFFI. |
| `BAML_LIBRARY_ASYNC_ONLY` | Set to `1` in Go generated SDKs to route every call through the async path. |

## Dev only

| Variable | What it does |
|---|---|
| `DEV_BAML_CLI_DISABLE_AGENT_DETECTION` | Boolean. Act as if not run by a coding agent. Set by `mise` tasks. |
| `DEV_BAML_QUERY_FAULT` | Crash injection spec for `baml_query_btel` telemetry query recovery tests. |
| `BAML_GC_STRESS` | Set to `1` (or `true` on native) to trigger a GC cycle on every allocation in `bex2_heap` and generated Node.js WASM launchers. |
| `BAML_GC_STATS` | Set to `1` or `true` to print post-STW GC summary lines in `bex2_heap`. |
| `BAML_MIGRATE_STRESS` | Set to `1` or `true` to force cross-worker task migration stress in `bex2_scheduler`. |
| `BAML_STACK_GUARD_PAGES` | Set to `1` or `true` to enable per-stack `mprotect(PROT_NONE)` guard pages in `bex2_scheduler`. |
| `BAML_VERIFY_IR` | When set, enables the Cranelift IR verifier in release builds (`baml_cranelift`). |
| `BAML_BOUNDARY_PLAN_OUT` | File path to write the `--shared` boundary export plan JSON (`baml_cli`). |
| `BAML_LOG_STREAM` | Set to `stdout` to direct `log.*` lines to stdout instead of stderr (set internally by `baml run` and `baml test`). |
| `BAML_CLI_OUTPUT_FORMAT` | Set to `json` to force JSON output from a native CLI entry point (set internally by `baml run`). |
| `BAML_WRAPPER_TELEMETRY_HOST` | Override the wrapper analytics endpoint (must be HTTPS or loopback HTTP). |

## Standard variables we read

- Terminal, environment, and analytics: `DO_NOT_TRACK` (CLI and wrapper analytics opt-out), `CLICOLOR`, `CLICOLOR_FORCE`, `CI`, `HOME`, `USERPROFILE`, `PATH`, `PATHEXT`.
- Coding-agent markers: `AI_AGENT`, `CLAUDECODE`, `CODEX_SANDBOX`, `PI_CODING_AGENT`, `OPENCODE_CLIENT`, `CURSOR_TRACE_ID`, `REPL_ID`, `ANTIGRAVITY_AGENT`, `AGENT`.
- Cloud and provider credentials (via `baml_std`): `AWS_*`, `GOOGLE_*`, `GCLOUD_*`, `CLOUDSDK_*`, and provider API key defaults (such as `OPENAI_API_KEY` and `ANTHROPIC_API_KEY`).
- HTTP client proxy settings: `HTTP_PROXY`, `http_proxy`, `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, `all_proxy`, `NO_PROXY`, `no_proxy`, `REQUEST_METHOD`.
- Native and Rust build tooling: `CC`, `CARGO_HOME`, `CARGO_TARGET_DIR`, `CARGO_TARGET_<TRIPLE>_LINKER`, `DYLD_FALLBACK_LIBRARY_PATH`, `LIB`.

`NO_COLOR` is honored through the `console` crate, not read directly by BAML code.

Not listed: test-, benchmark-, and CI-only variables.
