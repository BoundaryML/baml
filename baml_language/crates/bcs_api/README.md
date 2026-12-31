# BCS API

`bcs_api` is the Boundary Cloud Services (BCS) client layer used by BAML hosts (`baml_cli` and `btel_bcs` telemetry delivery). It wraps the published `bcs-sdk` crate, re-exporting its modules and adding BAML's environment resolution and credential-safe diagnostics.

## Features

| Feature | Default | Description |
|---|---|---|
| `auth` | yes | Enables `endpoint`, `store`, `diagnostics`, and `bcs-sdk/auth` (`auth`, `api_keys`, `error`, `query`, `Store`, `Client`, etc.). |
| `cloud` | no | Implies `auth`. Enables `services_endpoint`, `studio_endpoint`, `DEFAULT_SERVICES_URL`, `DEFAULT_STUDIO_URL`, and `bcs-sdk/cloud` (`cloud`, `CloudClient`). |
| `aws-crypto` | yes | TLS via `rustls` with `aws-lc-rs`. |
| `ring-crypto` | no | TLS via `rustls` with `ring` (disable `aws-crypto` when enabling this). |

The workspace dependency configures `bcs_api` with `default-features = false` so each host crate selects only the features it needs. `bcs-sdk` is always built with `vendored-protoc`.

## BAML-owned API

- `endpoint(configured: Option<&str>)` (`auth`): resolves the Boundary API gateway from `BOUNDARY_API_URL`, then `configured`, then `DEFAULT_API_URL` (`https://api.prod.bcs.boundaryml.com`).
- `store(endpoint: &Endpoint)` (`auth`): opens the endpoint-scoped login cache under `$BAML_HOME` (default `~/.baml`, falling back to `.baml`).
- `services_endpoint(api: &Endpoint)` (`cloud`): resolves the Boundary control plane from `BOUNDARY_CLOUD_SERVICES_URL`, defaulting to `DEFAULT_SERVICES_URL` (`https://services.cloud.boundaryml.com`) only when `api` is `DEFAULT_API_URL`. Not configurable in `baml.toml`; non-default API gateways require `BOUNDARY_CLOUD_SERVICES_URL` so a login's token is never sent to an unrelated control plane.
- `studio_endpoint(api: &Endpoint)` (`cloud`): resolves the Boundary Studio URL from `BOUNDARY_STUDIO_URL`, defaulting to `Some(DEFAULT_STUDIO_URL)` (`https://cloud.boundaryml.com`) only when `api` is `DEFAULT_API_URL`, and `Ok(None)` otherwise.
- `diagnostics` (`auth`): credential-safe failure classification (`FailureKind`, `Context`, `CredentialSource`, `Operation`, `Outcome`, `RecordingOverride`, `Diagnostic`, `ReportedError`). Hosts supply the `Outcome` appropriate to the operation.

## Re-exports from `bcs-sdk`

Always exported:

- `credentials`: redacted `Secret`, optional request `Target`, `LOCAL_API_KEY`, and process-local shared access-token state (`Authentication`, `RequestAuthorization`).
- `response` (`ApiErrorBody`, `HttpFailure`): redacted HTTP error parsing.
- `telemetry`: async build registration, upload preparation, heartbeat, and protobuf upload calls authorized by the upload plan.
- `upload`: upload wire contract and envelope types from `btel_core::upload`.

With feature `auth`:

- `auth`: device login flow and endpoint validation (`Client`, `DeviceLogin`, `Endpoint`, `LoginPoll`, `Session`, `StoredSession`, `Caller`).
- `api_keys`: read-only API-key identity and permission introspection (`VerifiedApiKey`, `Client::inspect_api_key`).
- `Store`: AWS-style JSON login cache under `<BAML_HOME>/login/cache/<sha256-of-canonical-endpoint>.json`, shared by CLI, bridges, and built programs. Stores the persistent session credential and caller profile as plaintext private to the OS user (`0700` dir / `0600` file on Unix; owner-only ACLs on Windows) and replaces files atomically.
- `query`: blocking NDJSON queries and cancellation.
- `error`: `Error` and `Result`.

With feature `cloud`:

- `cloud` / `CloudClient`: control-plane routes for a saved login (organizations, projects, environments, members, invitations, billing, and dashboards).

## Login cache locking & access-token lifecycle

On Windows, cache operations coordinate readers, atomic replacement, and logout across processes with an owner-only empty `<endpoint-hash>.lock` file beside the JSON file. The lock file contains no credentials and stays after logout; locks cover only local file operations, never HTTP requests. A blocked cache-directory path is reported as a storage error, not an absent login.

Construct `Authentication::shared` with the canonical endpoint and original credential, then attach per-operation `Target` metadata in a `RequestAuthorization`. Authentication state is shared process-wide by endpoint and original credential while targets stay specific to each operation.

For saved `bdry_session_` credentials, the first successful operation can return `Boundary-Access-Token` and `Boundary-Access-Expires-At`. Query and telemetry callers cache that `bdry_access_` token in process memory only and reuse it across authorized operations. Expiry falls back to the original credential; a cached token rejected with HTTP 401 is invalidated and retried once before admission. HTTP 403 does not trigger renewal. Secret API keys authenticate directly.

Concurrent bootstrap and renewal share a single in-flight operation across blocking query callers and async telemetry callers. Waiters receive the refreshed token or the renewal error; transport errors and cancellation release waiters so later operations can retry. HTTP calls and waiter notifications run outside the cache mutex.

Credentials are sent only to their configured API endpoint. Telemetry upload PUTs use protobuf bodies and the authorization returned by the upload plan.

## Embedded telemetry in artifacts

`baml bridge build --embed-telemetry` embeds a verified Boundary API key into generated bridge SDKs. (`baml build` also accepts the `--embed-telemetry` flag, though it currently rejects it with a usage error because embedded telemetry is not yet supported for `baml build` artifacts.)

`--embed-telemetry` is a boolean opt-in and takes no value. Without it, the builder neither reads nor verifies the embedding credential and embeds no API key.

When enabled, the builder reads the manifest-selected environment variable (which must hold a non-empty Unicode API key other than `local`), sends one read-only `POST /v1/auth/verify` request with `{"fullResponse":true}`, and requires a complete `200 OK` JSON introspection response (`baml cloud auth status` continues using default verification expecting `204 No Content`). It checks that:

- the key's owning organization slug and project name match `boundary.project` (`org_handle/project_name`),
- the key has no query permissions,
- the key has exactly one `environment` ingestion target, and
- resolved `ingest_environments` metadata matches `embed_telemetry_env` and the owning project and organization IDs.

Ambient `BOUNDARY_PROJECT` does not affect these checks. Embedding creates no new credential or grant and sends no source, bytecode, or digest. Any verification or compilation failure aborts before writing the artifact.

### Manifest configuration (`baml.toml`)

```toml
[boundary]
project = "publisher/app"
api_url = "https://api.prod.bcs.boundaryml.com"
upload_source = true

[telemetry.build]
on_initial_telemetry_failure = "warn"
initial_telemetry_warning_message = "Telemetry unavailable; continuing."
http_bodies = false
embed_telemetry_api_key_from_env_var = "BAML_WRAPPER_BOUNDARY_API_KEY"
embed_telemetry_env = "staging"

[telemetry.build.env_var_names]
BOUNDARY_PROJECT = "ACME_BOUNDARY_PROJECT"
BOUNDARY_API_KEY = "ACME_BOUNDARY_API_KEY"
BAML_TELEMETRY = "ACME_TELEMETRY"

[telemetry.bridge]
on_initial_telemetry_failure = "warn"
embed_telemetry_api_key_from_env_var = "BAML_BRIDGE_BOUNDARY_API_KEY"
embed_telemetry_env = "staging"
```

- `[telemetry.build]` and `[telemetry.bridge]` support the same settings and are configured independently. Legacy `[pack]` and `[generate]` tables are rejected.
- `boundary.upload_source` defaults to `true`; set it to `false` to omit source uploads from cloud recordings.
- Heap GC policy (`[build.gc]`) and runtime log/GC variable renames (`[build.env_var_names]`) are separate from telemetry. Generated SDKs read `BAML_GC_GROWTH` and `BAML_GC_MIN_GROWTH` directly (`[telemetry.bridge.gc]` is not supported, and `[telemetry.bridge.env_var_names]` cannot alias those names). See [Memory in ENV_VARS.md](../../ENV_VARS.md#memory).

### Runtime selection and failure policy

- **Destination bindings**: An embedded credential fixes the destination by default. Setting `BOUNDARY_PROJECT` and `BOUNDARY_API_KEY` together in `[telemetry.<build|bridge>.env_var_names]` exposes caller overrides: both select caller-owned ingestion, a project alone uses the caller's saved login, a key alone lets the API infer its bound ingestion environment, and `local` selects local recording. Empty values count as unset. An embedded publisher key is never reused for a caller-selected destination. Without an embedded key, omitted bindings accept the standard `BOUNDARY_PROJECT` / `BOUNDARY_API_KEY` variables and saved login.
- **Recording level**: Built programs and generated bridges bind `BAML_TELEMETRY` by default (or the renamed variable in `env_var_names`), read at runtime startup. It accepts `off`, `low`, `medium` (default), `high`, or booleans (`1/true/yes/on` selects the artifact default, `0/false/no/off` selects `off`), ignoring case and surrounding whitespace; empty means unset and malformed values disable recording. If a destination binding claims `BAML_TELEMETRY` (including Windows case aliases) without a distinct `BAML_TELEMETRY` rename, the artifact keeps its stored recording level.
- **Endpoint override**: `BOUNDARY_API_URL` overrides the baked endpoint, including on embedded artifacts. On an artifact, an invalid URL falls back to local recording rather than stopping execution.
- **Initial failure policy**: Built binaries, generated bridges, and ordinary CLI cloud recording all default to `warn`. Publishers can set `on_initial_telemetry_failure` to `abort`, `warn`, or `ignore`. Authorization begins in the background; on initial failure, `abort` cancels execution (returning an error in bridges while keeping the host process alive), `warn` prints the configured warning and continues, and `ignore` continues silently. After initial authorization succeeds, later telemetry failures are nonfatal under every policy.
- **Body redaction (`http_bodies = false`)**: At `medium` and `high`, network spans record request and response bodies (including streamed events). Setting `http_bodies = false` strips bodies at every level—including rendered prompts and raw model responses—while keeping method, sanitized URL/headers, status, timing, token usage, and failure status. It also suppresses error values on network and function spans regardless of trace options or function policies, because errors can quote response bodies. Omission or `true` records bodies.

After credential selection, embedded and caller-supplied API keys share the exact same authentication cache, target construction, heartbeat, upload preparation, and delivery path. An omitted runtime project is inferred from the key's ingestion permission; `embed_telemetry_env` is a build-time verification assertion, not a separate runtime routing mechanism.
