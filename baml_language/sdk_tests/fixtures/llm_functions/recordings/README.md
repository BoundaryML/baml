# LLM streaming replay recordings

Checked-in SSE payloads for the keyless streaming replay harness
(`baml_language/sdk_tests/fixtures/llm_functions/baml_src/replay/replay_server.baml`).
These files let SDK replay tests across Python, TypeScript, Rust, Java, and
Swift exercise the full bridge → BAML LLM client → HTTP → SSE → stream
consumption pipeline against recorded OpenAI Responses API streams — **no
`OPENAI_API_KEY` required at test time**.

Snapshots in this directory are managed by `insta` via the
`sdk_test_llm_recordings` crate (`baml_language/sdk_tests/harness/llm_recordings/`).
Do not hand-edit them; refresh them with the re-record flow below.

## Recordings and file roles

Each recording captures an SSE response for a fixture function in
`baml_src/lorem/functions.baml` using `StreamStub` (`openai.ResponsesClient`
with `gpt-5.4-nano`, posting to `https://api.openai.com/v1/responses`):

| Recording | Source fixture function | Request helper |
|-----------|------------------------|----------------|
| `replay_extract_string` | `lorem.stream_e2e_extract` | `lorem.stream_e2e_extract_recording_request` |
| `replay_extract_doc` | `lorem.stream_e2e_extract_doc` | `lorem.stream_e2e_extract_doc_recording_request` |

For each `<name>`:

| File | Role |
|------|------|
| `<name>.snap` | `insta` binary-snapshot metadata. |
| `<name>.snap.sse` | Raw SSE response body served verbatim by the replay server. |

`*.snap.new`, `*.snap.new.*`, and `*.pending-snap` are transient
`cargo insta review` artifacts and are git-ignored by `.gitignore`.

## Offline validation vs. live recording

Whether the recorder hits the network is decided solely by snapshot state and
`INSTA_UPDATE`:

- **Live capture** runs only when a `<name>.snap.sse` file is missing or when
  `INSTA_UPDATE=always` or `INSTA_UPDATE=force` is set. Capture builds the
  exact streaming request through the fixture's request helper, sends it with
  `curl` using `OPENAI_API_KEY`, validates the SSE stream, and writes the
  `insta` binary snapshot.
- **Offline validation** runs in every other state (including normal test runs
  under `infisical run --` with `OPENAI_API_KEY` set). It reads the checked-in
  `.snap.sse` files, validates them offline, makes no network calls, and leaves
  snapshots untouched.

In both modes, `validate_sse` in `tests/recordings.rs` checks that each
recording is non-empty, contains more than three `data:` lines, ends with a
Responses API terminal event (`response.completed`, `response.incomplete`, or
`response.failed`), and contains no `sk-` substring.

## Re-recording

Run these commands from `baml_language/` with `OPENAI_API_KEY` available (for
example via `infisical run --`). Use `cargo nextest` rather than plain
`cargo test` because the recorder sets process-global `BAML_REPLAY_*` env vars
and relies on per-test process isolation.

```bash
# Reviewable flow: delete target snapshot(s), re-capture, then review the diff.
rm sdk_tests/fixtures/llm_functions/recordings/replay_extract_doc.snap*
infisical run -- cargo nextest run -p sdk_test_llm_recordings
cargo insta review

# One-shot flow: force in-place update of all recordings.
INSTA_UPDATE=always infisical run -- cargo nextest run -p sdk_test_llm_recordings
```

## Updating downstream tests after re-recording

- The streaming E2E suites across Python (`test_streaming_e2e.py`), TypeScript
  (`streaming_e2e.test.ts`), Rust (`test_streaming_e2e.rs`), Java
  (`TestStreamingE2e.java`), and Swift (`TestStreamingE2E.swift`) assert only
  stream termination, `>= 10` partials, and value types — they do not pin exact
  response text. Python's `test_stream_tracing.py` and `test_on_event.py` also
  do not pin response text (though `test_on_event.py` expects the `openai` /
  `gpt-5.4-nano` model metadata and non-null usage).
- **Content-pinned test**:
  `sdk_tests/crates/python_pydantic2/llm_functions/customizable/test_dynamic_runtime_streaming.py`
  pins `_EXPECTED_FINAL` to the exact JSON object in `replay_extract_doc.snap.sse`.
  Update `_EXPECTED_FINAL` if you re-record `replay_extract_doc`.

## Secret-leak protection

Only the SSE response body is snapshotted (request headers are never written to
disk). During both recording and offline validation, `tests/recordings.rs`
asserts that no `sk-` substring appears in the SSE payload and also registers an
`insta` filter for `sk-` tokens.
