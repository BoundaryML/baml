# Environment variables

## Naming

- `BAML_*` for user-facing settings. `BAML_BRIDGE_*` for settings shared across bridges, `BAML_BRIDGE_<LANG>_*` for a single bridge.
- `DEV_BAML_<COMPONENT>_*` for dev-only knobs. Users never need these.
- Standard variables (`NO_COLOR`, `DO_NOT_TRACK`, `AWS_*`, etc.) keep their own names.
- Prefer a CLI flag. Add an environment variable only when it must be set before user code runs (such as bridge loading) or when tools spawning the CLI need it.
- In Rust crates, read environment variables through `baml_env` (enforced by Clippy in `clippy.toml`).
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
├── btel/                         fallback local telemetry recordings
├── telemetry.toml                CLI analytics opt-out (also read by the wrapper)
├── telemetry/                    CLI analytics event queue
├── wrapper-telemetry.toml        wrapper analytics opt-out
├── wrapper-telemetry/            wrapper analytics event queue
├── skill_check/                  skill check state
├── toolchains/<version>/         installed baml-cli, native/WASM libs (lib/<target>/), and Rust SDK (rust/)
├── manifest-cache/               cached release manifests
└── bridges/<version>/<target>/   native library, shared by every language
```

## Variables

| Variable | What it does |
|---|---|
| `BAML_HOME` | Relocate all BAML state (CI workspace, container, read-only home). Also redirects local `btel/` telemetry recordings away from the project directory. |
| `BAML_TOOLCHAIN` | Which toolchain `baml` runs: a channel, a version, or a path to a local `baml-cli`. Default `canary`. |
| `BAML_MANIFEST_BASE_URL` | Release manifest mirror used by the wrapper, CLI, and Go/Rust bridges. Default `https://pkg.boundaryml.com/manifest/v1`. |
| `BAML_LOG` | Level for `log.*` output: `off`, `error`, `warn`, `info`, `debug`, `trace`. For `baml run` and `baml test`, `--log` overrides it and the default is `info`. A `baml build --vm` executable prints none by default; set it to print to stderr. Publishers can rename it with `[build.env_var_names]` (`BAML_LOG = "ACME_LOG"`), but cannot disable it. Telemetry records `log.*` events regardless of this setting. |
| `BAML_TELEMETRY` | Runtime tracing level: `off`, `low`, `medium` (default), `high`, or a boolean (`true` selects `medium`, `false` selects `off`). Publishers can rename it via `[telemetry.build.env_var_names]` (built programs) or `[telemetry.bridge.env_var_names]` (generated SDKs). |
| `BAML_CONTEXT` | Process launch telemetry context as a JSON object (`{"distinct_id": ..., "metadata": {...}}`), `@path`, or `-` (stdin). Read by `baml run` (`--context` overrides it) and `baml build --vm` executables. |
| `BOUNDARY_API_URL` | Boundary API gateway for login, cloud queries, and telemetry. Overrides `[boundary].api_url`; default `https://api.prod.bcs.boundaryml.com`. |
| `BOUNDARY_CLOUD_SERVICES_URL` | Boundary control plane for `baml cloud` commands managing organizations, projects, environments, members, usage, and dashboards. Not settable in `baml.toml`. Defaults to `https://services.cloud.boundaryml.com` with the default API gateway; required with any other API gateway. |
| `BOUNDARY_STUDIO_URL` | Boundary Studio web console linked by `baml cloud` (such as the URL printed by `baml cloud dashboards create`). Defaults to `https://cloud.boundaryml.com` with the default API gateway; with any other API gateway, no links are printed unless this is set. |
| `BOUNDARY_API_KEY` | Non-interactive Boundary credential for cloud queries and telemetry. Takes precedence over saved user login. The sentinel `local` selects local recordings instead of cloud uploads when the artifact permits this binding. Renameable via `[telemetry.build.env_var_names]` or `[telemetry.bridge.env_var_names]`. |
| `BOUNDARY_PROJECT` | Cloud target as `org_handle/project_name`. Overrides `[boundary].project`; `baml cloud --project` takes precedence. Renameable via `[telemetry.build.env_var_names]` or `[telemetry.bridge.env_var_names]`. |
| `BAML_CLI_ALLOW_DIRECT` | Boolean. Hides the "don't run baml-cli directly" warning. Set by the wrapper. |
| `BAML_AWS_CREDENTIAL_PROCESS` | Boolean, off by default. Allows running an AWS profile's `credential_process` outside BAML's IO sandbox. |
| `BAML_UNSAFE_COMPILATION` | Boolean, off by default. When on, turns internal MIR verification errors into warnings and runs anyway (the named function may return wrong results or crash). Unlike other booleans, an invalid value leaves it off. |
| `BAML_GC_GROWTH` | How much the VM heap may grow between collections, as a multiple of surviving data: `0.25` to `1000`, at most two decimals. Default `4`. See [Memory](#memory). |
| `BAML_GC_MIN_GROWTH` | Minimum VM heap growth between collections and before the first: a binary size such as `4MiB` (`B`, `KiB`, `MiB`, `GiB`; a bare number is bytes), at least `1MiB`. Default `8MiB`. See [Memory](#memory). |

## Memory

BAML's VM heap is garbage collected. After each collection, the next one waits until the heap has grown by `growth` times the data that survived, and by at least `min_growth`. Memory in use is roughly the live data plus the allowed growth, and a collection needs extra room while copying survivors. Lower values use less memory and more collector time: collector work per allocated byte is roughly `1 / growth`, so `growth = 1` does about four times the collector work of the default `4`, and values below `1` are allowed but costly. Programs that allocate little barely notice either setting. `min_growth` keeps small programs from collecting constantly; lower it together with `growth` where memory is tight (AWS Lambda, small containers). These are not a hard memory limit.

| | Default | Environment | VM-built programs (`baml.toml`) |
|---|---|---|---|
| `growth` | `4` | `BAML_GC_GROWTH=2.5` | `[build.gc]` `growth = 2.5` |
| `min_growth` | `8MiB` | `BAML_GC_MIN_GROWTH=4MiB` | `[build.gc]` `min_growth = "4MiB"` |

- `baml run`, `baml test`, the playground, `baml build --vm` executables, and generated SDKs that load the native library read these two variables when the VM runtime starts. The WASM SDK cannot read environment variables and always uses the defaults.
- `baml build --vm` bakes `[build.gc]` into the binary. Other `baml build` backends (native, `--wasm`, `--recipe`) warn and ignore `[build.gc]` and GC entries in `[build.env_var_names]`; `baml run`, `baml test`, and `baml check` neither read nor validate `[build.gc]`. Legacy `[pack.gc]` and `[pack.env_var_names]` are rejected on VM builds.
- At startup, the environment variables override baked values independently. A publisher can rename the variables a VM-built binary reads with `[build.env_var_names]` (`BAML_GC_GROWTH = "ACME_GC_GROWTH"`), but cannot disable them, swap them to the other's standard name, or collide with another binding. Generated SDKs always read the standard names, so `[telemetry.bridge.env_var_names]` cannot point another binding at them.
- `baml build --vm` itself does not read these variables when compiling: they apply to the built program at runtime, not during compilation.
- Invalid values (`growth` below `0.25` or above `1000`, `min_growth` below `1MiB`, decimal units such as `MB`, non-numbers) stop startup with an error naming the variable, or fail `baml build --vm` naming the key. Empty means unset.
- A very large `min_growth` avoids collection until that much has been allocated since the last one, effectively turning the collector off.
- Each running engine has one heap and one policy shared by its spawned tasks. Multiple engines in one process each have their own heap and allowance.

## Native and WebAssembly build overrides

Used by `baml build` and `baml run --native` when locating toolchains, prebuilt runtimes, and linkers:

| Variable | What it does |
|---|---|
| `BAML_TOOLCHAIN_DIR` | Override the toolchain root used to locate native/WASM libraries, the Rust SDK, and bundled `lld`. |
| `BAML_RUNTIME_LIB`, `BAML_NATIVE_STD_LIB_DIR` | Override the prebuilt native runtime archive and native stdlib directory. |
| `BAML_WASM_RUNTIME_LIB`, `BAML_WASM_STD_LIB_DIR`, `BAML_WASM_COMPILER` | Override the `wasm32-unknown-unknown` runtime archive, stdlib directory, and `baml_wasm_compiler.wasm` sidecar (also read by generated Node.js WASM launchers). |
| `BAML_RUST_SDK_DIR` | Override the `baml_native_rt` Rust SDK directory. |
| `BAML_LLD`, `BAML_SYSROOT`, `BAML_RUSTC`, `BAML_CC` | Override the linker, sysroot, `rustc`, and C compiler used for native linking and Rust builds. |

## Bridges

Go, Rust, C++, Java, C#, and TypeScript load a native library. Python and Swift link it at build time. Only Go and Rust download it.

| Variable | What it does |
|---|---|
| `BAML_BRIDGE_PATH` | Absolute path to the exact native library to load. No download, no fallback. |
| `BAML_BRIDGE_DISABLE_DOWNLOAD` | Boolean. Never touch the network (Go and Rust). |
| `BAML_BRIDGE_SWIFT_ALLOW_MAIN_THREAD_SYNC` | Silences the warning about synchronous BAML calls on the main thread in Swift. |

## Dev only

| Variable | What it does |
|---|---|
| `DEV_BAML_BRIDGE_SKIP_VERSION_CHECK` | Boolean. Load a local native library with a different version. Requires `BAML_BRIDGE_PATH`. |
| `DEV_BAML_CLI_DISABLE_AGENT_DETECTION` | Boolean. Act as if not run by a coding agent. Set by `mise` tasks. |
| `DEV_BAML_VM_KPERF` | Boolean. Hardware performance counters around VM execution (Apple Silicon; per-op counts need the `kperf` feature on `bex_vm`). |
| `DEV_BAML_VM_OP_MIX` | Absolute path. Write a VM opcode n-gram frequency report at exit. Needs the `kperf` feature on `bex_vm`. |
| `DEV_BAML_QUERY_FAULT` | Crash injection spec for telemetry query recovery tests. |
| `DEV_BAML_HEAP_VERIFY` | `off`, `quick`, or `full`. Needs the `heap_debug` feature. |
| `DEV_BAML_TELEMETRY_DIAGNOSTICS_FILE` | Absolute path. Each engine appends one JSON line of telemetry diagnostics at shutdown. Needs the `telemetry_diagnostics` feature. |
| `DEV_BAML_PLAYGROUND_DIR`, `DEV_BAML_PLAYGROUND_PORT` | Serve the playground from a local build directory or dev server port. |
| `BAML_DEBUG_EXECUTED_OPCODES` | Absolute path. Write executed VM opcodes at exit (only compiled in `debug_assertions` builds). |
| `BAML_GC_STRESS` | Set to `1` to enable GC stress mode in generated Node.js WASM launchers. |
| `BAML_WRAPPER_TELEMETRY_HOST` | Override the wrapper analytics endpoint (must be HTTPS or loopback HTTP). |

## Standard variables we read

- Terminal, environment, and analytics: `DO_NOT_TRACK` (CLI and wrapper analytics opt-out), `CLICOLOR`, `CLICOLOR_FORCE`, `CI`, `HOME`, `USERPROFILE`, `PATH`, `SHELL`, `DISPLAY`, `WAYLAND_DISPLAY`, `SSH_CONNECTION`, `SSH_TTY`.
- Coding-agent markers: `AI_AGENT`, `CLAUDECODE`, `CODEX_SANDBOX`, `PI_CODING_AGENT`, `OPENCODE_CLIENT`, `CURSOR_TRACE_ID`, `REPL_ID`, `ANTIGRAVITY_AGENT`, `AGENT`.
- Cloud credentials: `AWS_*`, `GOOGLE_*`, `GCLOUD_*`, `CLOUDSDK_*`.
- HTTP client proxy and TLS settings: `HTTP_PROXY`, `http_proxy`, `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, `all_proxy`, `NO_PROXY`, `no_proxy`, `REQUEST_METHOD`, `SSL_CERT_FILE`, `SSL_CERT_DIR`.
- Native and Rust build tooling: `CC`, `CARGO_TARGET_DIR`, `CARGO_TARGET_<TRIPLE>_LINKER`, `DYLD_FALLBACK_LIBRARY_PATH`, `LIB`.
- CI branch detection for build metadata: `GITHUB_REF_NAME`, `CI_COMMIT_REF_NAME`, `BUILDKITE_BRANCH`, `CIRCLE_BRANCH`.

`NO_COLOR` is honored through the `console` crate, not read directly by BAML code.

`NAPI_RS_NATIVE_LIBRARY_PATH`, `NAPI_RS_FORCE_WASI`, and `NAPI_RS_ENFORCE_VERSION_CHECK` belong to the generated napi-rs loader, not to BAML (the TypeScript bridge sets `NAPI_RS_NATIVE_LIBRARY_PATH` when `BAML_BRIDGE_PATH` is configured).

Not listed: test-, benchmark-, and CI-only variables, Ruby, and the legacy `engine/`.
