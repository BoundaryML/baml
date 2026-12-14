# Environment variables

## Naming

- `BAML_*` for things users set. `BAML_BRIDGE_*` for anything every bridge shares, `BAML_BRIDGE_<LANG>_*` for one bridge.
- `DEV_BAML_<COMPONENT>_*` for dev-only knobs. Users never need these.
- Standard vars (`NO_COLOR`, `DO_NOT_TRACK`, `AWS_*`) keep their own names.
- Prefer a CLI flag. Add an env var only if it has to be set before user code runs (bridge loading), or tools that spawn the CLI need it.
- Booleans: `1/true/yes/on` or `0/false/no/off`, in any case, with spaces around them ignored. Empty means unset. A bad value is an error.
- Order: flag, then env, then project config, then default.

## Where state lives

BAML files are under `BAML_HOME` (default `~/.baml`). Following the [AWS login-cache pattern](https://docs.aws.amazon.com/sdkref/latest/guide/feature-login-credentials.html), each Boundary API endpoint has a JSON login file at `login/cache/<sha256-of-canonical-endpoint>.json`, shared by native CLI, SDK and packed hosts. It contains the persistent session credential and caller profile; temporary access tokens remain in process memory. Login writes atomically, and logout removes the file after attempting server revocation.

Login files are plaintext and private to the OS user: directory `0700` and file `0600` on Unix, owner-only ACLs on Windows. Other processes running as the same OS user can read them. Missing files mean no saved login; unreadable or malformed files produce an error that identifies the path.

Windows keeps an empty `login/cache/<endpoint-hash>.lock` beside each credential file to coordinate reads, atomic replacements and logout across processes. It contains no credentials and remains after logout; no lock is held during network requests.

```
~/.baml/
├── config.toml, state.toml       wrapper
├── creds.json, feedback.json     anonymous feedback state (no login credentials)
├── login/cache/                  shared Boundary login cache
│   └── <endpoint-hash>.json       saved login for one endpoint
├── telemetry.toml                CLI analytics opt-out
├── toolchains/<version>/         installed baml-cli
├── manifest-cache/
└── bridges/<version>/<target>/   native library, shared by every language
```

## Variables

| Variable | What it does |
|---|---|
| `BAML_HOME` | Move all BAML state (CI workspace, container, read-only home). |
| `BAML_TOOLCHAIN` | Which toolchain `baml` runs: a channel, a version, or a path to a local `baml-cli`. Default `canary`. |
| `BAML_MANIFEST_BASE_URL` | Release manifest mirror, used by the wrapper and the bridges. |
| `BAML_LOG` | Level for `log.*` output: `off`, `error`, `warn`, `info`, `debug`, `trace`. For `baml run` and `baml test` it is the same as `--log` and defaults to `info`. A packed program prints none by default; set it to print them to stderr. Its publisher can rename the variable with `[pack.env_var_names]` (`BAML_LOG = "ACME_LOG"`), but cannot turn it off. Telemetry records `log.*` events whatever this is set to. |
| `BAML_TELEMETRY` | Runtime tracing level: `off`, `low`, `medium` (default), `high`. Set `off` to disable recording and cloud uploads in CLI runs/tests and native generated SDKs/packed programs using the standard control, including when logged in. |
| `BOUNDARY_API_URL` | Boundary API gateway for login, cloud queries and telemetry. Overrides `[boundary].api_url`; default `https://api.prod.bcs.boundaryml.com`. |
| `BOUNDARY_CLOUD_SERVICES_URL` | Boundary control plane for the `baml cloud` commands that manage organizations, projects, environments, members, usage and dashboards. Not settable in baml.toml. Default `https://services.cloud.boundaryml.com` when the API gateway is the default one. Required with any other API gateway. |
| `BOUNDARY_STUDIO_URL` | Boundary Studio, the web console that `baml cloud` links to, such as the URL `baml cloud dashboards create` prints. Default `https://cloud.boundaryml.com` when the API gateway is the default one; with any other API gateway, no links are printed unless this is set. |
| `BOUNDARY_API_KEY` | Non-interactive Boundary credential for cloud queries and telemetry. Takes precedence over saved user login. The sentinel `local` selects local recordings instead of cloud uploads when the artifact permits this API-key binding. |
| `BOUNDARY_PROJECT` | Cloud target as `org_handle/project_name`. Overrides `[boundary].project`; `baml cloud --project` takes precedence. |
| `BAML_CLI_ALLOW_DIRECT` | Hides the "don't run baml-cli directly" warning. The wrapper sets it. |
| `BAML_AWS_CREDENTIAL_PROCESS` | Allow running an AWS profile's `credential_process`. Off by default because it runs a program. |
| `BAML_UNSAFE_COMPILATION` | Boolean, off by default. On, it makes an internal compiler error about wrong MIR a warning, and runs the program anyway. The function it names can return a wrong result or crash. Unlike the other booleans, a bad value leaves it off. |
| `BAML_GC_GROWTH` | How much the heap may grow between collections, as a multiple of the data that survived the last one: `0.25` to `1000`, at most two decimals. Default `4`. See [Memory](#memory). |
| `BAML_GC_MIN_GROWTH` | The least the heap may grow between collections, and before the first: a size such as `4MiB` (`B`, `KiB`, `MiB`, `GiB`; a bare number is bytes), at least `1MiB`. Default `8MiB`. See [Memory](#memory). |
| `BAML_WASM_RUNTIME` | The wasm runtime module that `baml pack --wasm` links programs into: a `.wasm` file, or a directory holding `<flavour>/runtime.relocs.wasm` or `<flavour>/runtime.wasm`. `--wasm-runtime` takes precedence. Without either, `baml pack --wasm` looks in `wasm-runtime/<flavour>/` next to `baml-cli` and in its parent directory. |
| `BAML_WASM_MOUNT` | For a program packed with `baml pack --wasm` and run with `node <name>.mjs`: host directories to copy into the program's in-memory file system at the same paths, separated by `:` (`;` on Windows). The program's changes under them are written back when it exits. Without it the program sees an empty file system. |
| `BAML_MAX_HEAP_BYTES` | For a program packed with `baml pack --wasm` and run with `node <name>.mjs`: the heap limit in bytes. |

## Memory

BAML's heap is garbage collected. After each collection, the next one waits until the heap has grown by `growth` times the data that survived, and by at least `min_growth`. Memory in use is then roughly the live data plus the allowed growth, and a collection needs extra room while it copies the survivors. Lower values use less memory and more collector time: collector work per allocated byte is about `1 / growth`, so `growth = 1` does about four times the collector work of the default `4`, and values below `1` are allowed but costly. Programs that allocate little barely notice either setting. `min_growth` keeps small programs from collecting constantly; lower it, together with `growth`, where memory is tight (AWS Lambda, small containers). These are not a hard memory limit.

| | Default | Environment | Packed programs (`baml.toml`) |
|---|---|---|---|
| growth | `4` | `BAML_GC_GROWTH=2.5` | `[pack.gc]` `growth = 2.5` |
| min_growth | `8MiB` | `BAML_GC_MIN_GROWTH=4MiB` | `[pack.gc]` `min_growth = "4MiB"` |

- `baml run`, `baml test`, the playground and the generated SDKs that load the native library read the two variables when the runtime starts. The WASM SDK cannot read environment variables and always uses the defaults.
- `baml pack` bakes `[pack.gc]` into the binary. Only `baml pack` checks `[pack.gc]`; `baml run`, `baml test` and `baml check` neither read nor validate it. At startup the variables still win over the baked values, each setting on its own. A publisher can rename the variables the binary reads with `[pack.env_var_names]` (`BAML_GC_GROWTH = "ACME_GC_GROWTH"`), but cannot turn them off; a GC variable cannot be renamed to the other one's standard name. Generated SDKs always read the standard names, so `[bridge.env_var_names]` cannot point another binding at them.
- `baml pack` itself does not read the variables: they apply to the packed program when it runs, not to the packing.
- A value that cannot work (`growth` below `0.25`, `min_growth` below `1MiB`, a decimal unit such as `MB`, anything that is not a number) stops startup with an error naming the variable, or fails `baml pack` naming the key. Empty means unset.
- A very large `min_growth` means no collection until that much has been allocated since the last one, which in practice turns the collector off.
- Each running program (one engine) has one heap and one policy, shared by its spawned tasks. Several engines in one process each get their own heap and allowance.

## Bridges

Go, Rust, C++, Java, C# and TypeScript load a native library. Python and Swift link it at build time. Only Go and Rust download it.

| Variable | What it does |
|---|---|
| `BAML_BRIDGE_PATH` | Use this exact library. No download, no fallback. |
| `BAML_BRIDGE_DISABLE_DOWNLOAD` | Never touch the network. |
| `BAML_BRIDGE_SWIFT_ALLOW_MAIN_THREAD_SYNC` | Silences the debug warning about sync calls on the main thread. |

## Dev only

| Variable | What it does |
|---|---|
| `DEV_BAML_BRIDGE_SKIP_VERSION_CHECK` | Load a local library with a different version. Needs `BAML_BRIDGE_PATH`. |
| `DEV_BAML_CLI_DISABLE_AGENT_DETECTION` | Act as if not run by a coding agent. Set by the `mise` tasks. |
| `DEV_BAML_VM_KPERF` | Hardware counters around VM execution (Apple Silicon). |
| `DEV_BAML_QUERY_FAULT` | Crash injection for telemetry recovery tests. |
| `DEV_BAML_HEAP_VERIFY` | `off`, `quick`, `full`. Needs the `heap_debug` feature. |
| `DEV_BAML_TELEMETRY_DIAGNOSTICS_FILE` | Absolute path; each engine appends one JSON line of telemetry diagnostics at shutdown. Needs the `telemetry_diagnostics` feature. |
| `DEV_BAML_PLAYGROUND_DIR`, `DEV_BAML_PLAYGROUND_PORT` | Serve the playground from a build or a dev server. |

## Standard variables we read

`DO_NOT_TRACK` (the CLI analytics opt-out), `CLICOLOR`, `CLICOLOR_FORCE`, `CI`, `HOME`, `USERPROFILE`, `PATH`, `SHELL`, `DISPLAY`, `WAYLAND_DISPLAY`, `SSH_CONNECTION`, `SSH_TTY`, the coding-agent markers (`CLAUDECODE`, `AGENT`, `AI_AGENT`, `CODEX_SANDBOX`, `CURSOR_TRACE_ID`, `OPENCODE_CLIENT`, `PI_CODING_AGENT`, `REPL_ID`), `AWS_*`, `GOOGLE_*`, `GCLOUD_*`, `CLOUDSDK_*`.

`NO_COLOR` is honored through the `console` crate, not read by BAML code.

`NAPI_RS_NATIVE_LIBRARY_PATH`, `NAPI_RS_FORCE_WASI` and `NAPI_RS_ENFORCE_VERSION_CHECK` belong to the generated napi-rs loader, not to us.

Not listed: test, benchmark and CI-only variables, Ruby, and the old `engine/`.
