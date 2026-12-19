# `llm_mock` — Mock Provider Servers for Native LLM Client Tests

Shared, pure-BAML fake provider servers built on `baml.http.Server`. Per-provider test namespaces (`llm_openai_chat`, `llm_openai_responses`, `llm_anthropic`, `llm_google`, `llm_bedrock`, `llm_timeouts`, `llm_error_taxonomy`, `llm_stream_contract`, …) drive their clients against these mocks so the default test suite stays offline and runs in CI with no credentials. Real provider calls are gated under `testset "live"` blocks (for example in `../llm_live_smoke/`, `../llm_providers/`, and individual provider namespaces) and selected only via the `live` test profile.

## Files

| File | Purpose |
|---|---|
| `mock_provider.baml` | Mock JSON, SSE, and AWS event-stream servers, shared media journal fixtures, and self-tests |
| `example_openai_client.baml` | Runnable template driving `openai.ResponsesClient` against both the JSON and SSE mocks |
| `README.md` | This file |

---

## 1. Running the Suite

Build `baml-cli` from `baml_language/`:

```bash
cargo build -p baml_cli --bin baml-cli
```

Run tests against the `baml_tests` corpus (`crates/baml_tests/baml_src`). Note that in a git repository `baml-cli test` runs incrementally (only tests affected since `HEAD`) unless `--all` is passed; set `BAML_CLI_ALLOW_DIRECT=1` to suppress the direct-invocation warning when calling `target/debug/baml-cli` directly:

```bash
# Full offline suite — uses the default `offline` profile (no keys, no network)
BAML_CLI_ALLOW_DIRECT=1 target/debug/baml-cli test --all \
    --project-dir crates/baml_tests/baml_src

# One namespace or one test case
BAML_CLI_ALLOW_DIRECT=1 target/debug/baml-cli test --all \
    --project-dir crates/baml_tests/baml_src -i "llm_mock"
BAML_CLI_ALLOW_DIRECT=1 target/debug/baml-cli test --all \
    --project-dir crates/baml_tests/baml_src -i "mock_sse_streams_events"

# List selected tests without running them
BAML_CLI_ALLOW_DIRECT=1 target/debug/baml-cli test --all \
    --project-dir crates/baml_tests/baml_src --list
```

Live tests (real provider endpoints, credentials injected via Infisical from the repo root):

```bash
infisical run --env=dev-llm-provider-tests -- \
    env BAML_CLI_ALLOW_DIRECT=1 baml_language/target/debug/baml-cli test --all \
    --project-dir baml_language/crates/baml_tests/baml_src --profile live

# One provider / namespace only
infisical run --env=dev-llm-provider-tests -- \
    env BAML_CLI_ALLOW_DIRECT=1 baml_language/target/debug/baml-cli test --all \
    --project-dir baml_language/crates/baml_tests/baml_src --profile live -i "::live::anthropic"
```

### Profiles and Selectors

Test profiles for this corpus are defined in `../../baml.toml` (`crates/baml_tests/baml.toml`):

- `offline` (default): `["-x", "::live::", "-x", "root.fixtures."]`
- `live`: `["-i", "::live::"]`

Use `--no-profile` to ignore profiles. Selectors match case-sensitively against canonical IDs (`root.<namespace>::<testset>::<test>`): plain strings match as substrings, while selectors containing `*` act as anchored globs (`*` matches `::`). Excludes always win, and CLI `-i` narrows the active profile's selection rather than OR-ing with it.

When scripting, set `BAML_HOME` to a temporary directory so CLI state stays isolated from your home directory.

---

## 2. Mock API

Cross-namespace references in `baml_tests/baml_src` use `root.`-absolute paths, e.g. `root.llm_mock.mock_json_serve(...)` and `root.llm_mock.MockResponse.ok(...)`.

### 2.1 JSON Mock (`mock_json_serve`)

```baml
function mock_json_serve<T, E>(
    responses: root.llm_mock.MockResponse[],
    body: (mock: root.llm_mock.MockJsonServer) -> T throws E,
    response_delay_ms: int = 0,
) -> T throws E | baml.errors.Io
```

`baml.errors.Io` is in the `throws` set because `baml.http.Server.bind` can fail.

- Binds `127.0.0.1:0` and answers **any** HTTP method/path (so one helper works for `/responses`, `/v1/messages`, `/v1beta/models/…:generateContent`, etc.).
- Serves `responses` in order and **repeats the last response** once exhausted, allowing single-response tests or multi-turn agent/tool loops.
- When `response_delay_ms > 0`, streams the response body after sleeping `response_delay_ms` (used for request-timeout tests; client hangup `Io` errors during teardown are ignored while other `Io` errors propagate).
- Cancels the server task via `defer` on exit, including when `body` throws.

```baml
class MockResponse {
    status: int,
    body: string,
    headers: map<string, string>,

    function ok(body: string) -> MockResponse                 // 200 + JSON body
    function error(status: int, body: string) -> MockResponse // 4xx/5xx + JSON body
    function with_headers(status: int, body: string, headers: map<string, string>) -> MockResponse
}
```

`content-type: application/json` is sent by default; entries in `headers` override it.

```baml
class MockJsonServer {
    server: baml.http.Server,
    responses: MockResponse[],
    response_delay_ms: int,
    requests: MockRequest[],                  // every captured request, in order

    function base_url(self) -> string         // "http://127.0.0.1:<port>"
    function request_count(self) -> int
    function last_request(self) -> MockRequest // panics if no request was captured
}

class MockRequest {
    method: string,
    url: string,                              // origin-form, e.g. "/v1/messages?key=abc"
    headers: map<string, string>,             // lowercased by the HTTP layer
    body: string,

    function json(self) -> json                      // parses body for baml.json.path<T>
    function header(self, name: string) -> string?   // case-insensitive lookup
    function path(self) -> string                    // url without query string
    function query(self) -> string?                  // query string without leading "?"
}
```

Example request-shape assertions:

```baml
let sent = mock.last_request();
assert.equal(baml.json.path<string>(sent.json(), ".model"), "claude-haiku-4-5");
assert.equal(sent.header("x-api-key"), "test-key");
assert.equal(baml.json.path_or<int>(sent.json(), ".max_tokens", 0), 8192);
```

### 2.2 SSE Mock (`mock_sse_serve`)

```baml
function mock_sse_serve<T, E>(
    events: string[],
    body: (mock: root.llm_mock.MockSseServer) -> T throws E,
    chunk_delay_ms: int = 10,
    first_event_delay_ms: int = 0,
) -> T throws E | baml.errors.Io
```

- Each element of `events` is one SSE event **without** the trailing blank line. The server appends `\n\n` and flushes each event as its own chunk write, waiting `first_event_delay_ms` before the first chunk (useful for first-token timeout tests) and `chunk_delay_ms` between chunks.
- Keep `chunk_delay_ms` non-zero for streaming tests: a buffered single-write response arrives in one socket read and can mask streaming/partial-decode bugs (see `baml_language/sdk_tests/fixtures/llm_functions/baml_src/replay/replay_server.baml`).
- `MockSseServer` exposes the same `base_url()`, `requests`, `request_count()`, and `last_request()` surface as `MockJsonServer`.

Event constructors:

```baml
function sse_data(data: string) -> string                 // "data: {…}"          (OpenAI)
function sse_event(name: string, data: string) -> string  // "event: x\ndata: {…}" (Anthropic)
function sse_events(body: string) -> string[]             // split a recorded SSE body
```

When reading raw SSE directly in a test, `baml.http.send_sse(req)` returns an `SseStream` whose `next()` yields a JSON array string of `{"event","data","id"}` objects per batch (or `null` at end of stream) — see `../streaming_sse_primitives/streaming_sse_primitives.baml`.

### 2.3 AWS Event-Stream Mock (`mock_eventstream_serve`)

For binary `application/vnd.amazon.eventstream` streams (AWS Bedrock `ConverseStream`):

```baml
function mock_eventstream_serve<T, E>(
    frames: uint8array[],
    body: (mock: root.llm_mock.MockSseServer) -> T throws E,
    chunk_delay_ms: int = 10,
) -> T throws E | baml.errors.Io

function eventstream_frame(header_names: string[], header_values: string[], payload: string) -> uint8array
function eventstream_event(event_type: string, payload: string) -> uint8array
function eventstream_exception(exception_type: string, message: string) -> uint8array
```

Each frame includes valid big-endian lengths and IEEE CRC32 prelude/message checksums, streamed one frame per chunk write under `content-type: application/vnd.amazon.eventstream`.

### 2.4 Shared Media Journal Fixtures

`mock_provider.baml` also provides shared fixtures for provider media Accept / Degrade / Reject tests:

- `media_journal(requested_model: string, media: image | audio | video | pdf) -> ai.Journal`
- `parallel_media_journal(requested_model: string, media: image | audio | video | pdf) -> ai.Journal`
- `degrade_note(tool: string) -> string`
- `media_png() -> image`
- `media_mp3() -> audio`

---

## 3. Driving a Real Client Against a Mock

Because the mock port is ephemeral and only known at runtime (and `baml.env` has no `set`), a module-level `const` client evaluated at init time cannot point at it. Construct the client inside the mock callback and pass it to `ai.Agent` or `ai.stream.from_spec` — matching how direct LLM function calls desugar in `crates/baml_compiler2_ast/src/lower_expr_body.rs`:

```baml
// Non-streaming
let cl = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = mock.base_url(),
);
let result = ai.Agent.new(client = cl).run(MockEcho@spec("Say pong."));
// result.value, result.journal, result.usage

// Streaming (write the output type parameter T explicitly on from_spec<T>)
let stream = ai.stream.from_spec<string>(MockEcho@spec("Say pong."), client = cl);
stream.final()
```

See `example_openai_client.baml` for a complete runnable example.

To test a client below the runner (without prompt rendering or SAP):

- Call `cl.render(input)` (`ai.Client.render`) to inspect the constructed `baml.http.Request` with no mock server at all.
- Call `cl.invoke(input)` (`ai.Client.invoke`) or `cl.invoke_stream(input)` (`ai.stream.StreamingClient.invoke_stream`) with an `ai.ModelTurnInput` against a mock server.

---

## 4. Authoring Notes

1. **Cross-namespace references use `root.`-absolute paths.** Within `llm_mock`, short names work; from any other namespace, qualify them (`root.llm_mock.MockResponse.ok(...)`).
2. **Testsets run children in parallel by default.** Anything that can contend on rate limits or shared resources should use `testset "…" with testing.Sequential()`. Available runners in `baml_std/testing/runners.baml`:
   - Testset runners: `testing.Sequential()`, `testing.PassRate(threshold)`
   - Per-test runners: `testing.Retry(max_attempts)`, `testing.Quorum(n, m)`
3. **Env-gated live tests and empty selections.** Live tests should live inside a `testset "live"` (typically `with testing.Sequential()`) so the default `offline` profile (`-x "::live::"`) prunes them before any env reads or network calls occur. Note that an empty test selection passes without running anything — keep an always-registered leaf (such as `preconditions` in `../llm_live_smoke/live_smoke.baml`) if a whole live group can be gated off, or log with `log.warn` (visible at the default `--log info` level). Note that `testing.Outcome` is `"pass" | "fail" | "error" | "skip"` (where `"skip"` is emitted by the scheduler, e.g. under `--fail-fast`, not by user test bodies).
4. **Keep provider tests in `crates/baml_tests/baml_src/`, not in `crates/baml_builtins2/baml_std/`.** `baml-cli test` discovers tests via `testing.registry()`, which defaults to `reflect.Package.root()` (the project's root package), so `test` blocks placed in stdlib packages are not collected.
5. **Corpus compilation & CI.**
   - `crates/baml_tests/src/corpus.rs` compiles every `.baml` file under `baml_src/` together and asserts **zero error diagnostics**. (Compiler snapshots in `snapshots/baml_src/` are opt-in via `crates/baml_tests/src/corpus_snapshot_policy.rs`, though any non-error diagnostics in a directory are snapshotted as `diagnostics.snap`.)
   - `crates/baml_cli/tests/baml_corpus.rs` runs `baml-cli test --all --project-dir crates/baml_tests/baml_src` in CI with no provider keys. Any network-touching test outside `::live::` will fail CI.
6. **Top-level helper functions vs. locals in `test` blocks.** Older files in `baml_src/` put test logic in top-level helper functions with thin `test` blocks to work around a historical VM local-boxing bug; that bug is fixed (pinned in `../test_block_locals/test_block_locals.baml`), though helper functions remain a clean pattern for sharing setup.

---

## 5. Adding a Provider Test Namespace

1. Create `crates/baml_tests/baml_src/<provider>/` with your `.baml` test file(s).
2. Drive offline cases against `root.llm_mock.mock_json_serve`, `root.llm_mock.mock_sse_serve`, or `root.llm_mock.mock_eventstream_serve` (or assert directly on `cl.render(input)` for pure request-shape checks).
3. Keep any real-endpoint tests inside `testset "live" with testing.Sequential()` (in your namespace or in `../llm_live_smoke/live_smoke.baml` / `../llm_providers/providers.baml`).
4. Verify locally from `baml_language/`:
   ```bash
   BAML_CLI_ALLOW_DIRECT=1 target/debug/baml-cli test --all \
       --project-dir crates/baml_tests/baml_src -i "<provider>"
   cargo test -p baml_tests corpus_snapshots
   ```
