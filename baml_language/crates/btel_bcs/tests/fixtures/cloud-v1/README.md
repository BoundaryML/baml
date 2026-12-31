# Cloud v1 contract fixtures

Frozen wire-contract fixtures for `btel_bcs` cloud uploads, exercised by
[`tests/golden_uploads.rs`](../../golden_uploads.rs) against local `wiremock`
servers. These are proposed client-side contract examples for cross-repository
review with BCS, not proof of adoption by a deployed BCS server.

`cloud-v1` names the outer HTTP/JSON prepare protocol and protobuf upload
envelope (`btel.upload.v1.UploadEnvelope`, `format_version = 1`, defined in
`btel-core`'s `proto/upload/v1.proto`). Embedded payloads use recording format
v2.3 (`btel.recording.v2.RecordingFile`, `format_major = 2`, `format_minor = 3`)
and CAS snapshot format v6 (`btel_core::cas::VERSION = 6`).

Each case directory is an independent scenario rather than a multi-file sequence
within one recording; all scenarios reuse the same fixed recording ID and file
sequence.

## Upload cases

| Directory | Candidates | Expected physical PUTs |
| --- | --- | --- |
| `inline` | Scalar `10` inline | Recording with one inline CAS blob |
| `batch` | Scalars `10`, `11` in one batch | Recording without CAS; batch with both blobs in order |
| `standalone` | Scalar `10` standalone (`size_class: LARGE`) | Recording without CAS; one standalone CAS envelope |
| `all-skip` | Scalars `10..=14` all `already_available` | Recording without CAS; all three CAS-only targets removed |
| `mixed` | Inline `10`, batch `11`, skip `12`, standalone `13`, skip `14` | Recording with `10`; batch with `11`; standalone `13` |
| `expired` | Scalar `10` inline | None: target URL expired despite a future plan expiration |
| `recording-only` | Zero candidates | Recording without CAS |

In `mixed`, candidate `2` is pruned from a nonempty batch, candidate `4`'s
single-member batch target is dropped entirely, and all four server
dispositions (`inline_with_recording`, `member_of_batch`, `already_available`,
`separate_object`) coexist. In `all-skip`, the inline member is pruned from the
recording target while the recording itself is still uploaded.

Each case directory contains:

- `prepare.json`: exact `PrepareUploadsRequest` JSON expected on the prepare
  POST. Object-key order and whitespace are ignored; array order and all fields
  are checked strictly.
- `response.json`: fixed authored `PrepareUploadsResponse` JSON served with HTTP
  `200` (never synthesized from the incoming request).
- `puts.json`: expected prepare path and headers, plus each expected PUT's
  `upload_id`, `path`, `query`, `headers`, `body_file`, decoded byte `length`,
  and lowercase hex `sha256`.
- `*.hex`: exact `btel.upload.v1.UploadEnvelope` protobuf wire bytes as
  lowercase hex text. Lengths and SHA-256 digests apply to decoded bytes, not
  the hex text or trailing newline.

`expired/puts.json` has `"uploads": []` and a `forbidden_body` entry describing
the envelope that must never be sent over HTTP. The test asserts
`DeliveryError::Expired` and zero PUT requests. Non-expired timestamps are fixed
at `4102444800000` (`2100-01-01T00:00:00Z`); the expired target uses `1`, so no
test sleeps or overrides the clock.

Recording and CAS targets may upload concurrently, so tests match PUTs by URL
path and `upload_id` rather than arrival order. After `BcsDelivery::finish()`
drains, `SnapshotPool::stats().in_use` must be `0` in every case, including
`expired` and `all-skip`.

## Sources and invariants

`sources/manifest.json` freezes canonical source encodings produced by the real
encoders (verified byte-for-byte by `source_encoding_goldens`):

- **Snapshots**: five `SnapshotPool` scalar `SnapshotValue::Int` values `10`
  through `14`, their CAS v6 IDs, 46-byte CAS v6 blobs, lengths, and SHA-256
  digests.
- **Recordings**: four `RecordingBuilder` outputs (0, 1, 2, and 5 candidates)
  with recording ID `[7; 16]` (`07070707070707070707070707070707`), sequence
  `1`, one `AggregateDelta { count: 1, .. }`, and `SpanRecord::FunctionSpanCompletionOk`
  captures referencing those exact snapshot IDs (including IDs the server later
  skips). These are recording fragments without definition or clock sections.

To keep recordings deterministic without bypassing private APIs,
`golden_uploads.rs` allocates six `TelemetryId` values once and asserts they are
`1..=6` (thread/parent ID `1`, span completion IDs `2..=6`), with
`CallPathId::new_non_root(7)`, `entered_at = 100`, `exited_at = 200`, and
`await_time = AwaitDuration::ZERO`. No wall-clock epoch or random span ID
appears in the source bytes.

Proposed upload membership is passed explicitly to
`BcsDeliveryHandle::try_submit` from each case's `prepare.json` rather than
derived from default size thresholds, which allows `standalone` and `mixed` to
exercise `size_class: "LARGE"` with small scalar blobs. Every `EnvelopeBlob` in
the upload envelopes carries `logical_bytes_approx_v1 = 16` (for a scalar
int64).

The test suite independently verifies:

- `source_encoding_goldens`: live `RecordingBuilder` and `SnapshotPool` outputs
  match `sources/manifest.json`.
- `fixture_envelopes_embed_exact_sources_and_ordered_membership`: every checked-in
  `*.hex` envelope decodes as `UploadEnvelope` v1 with exact `plan_id`,
  `upload_id`, recording bytes, ordered `blobs`, `snapshot_format_version`,
  `blob_sha256`, `logical_bytes_approx_v1`, and whole-envelope length/SHA-256.
- `fixed_upload_contract_on_http_wire`: end-to-end `BcsDelivery` wire behavior
  across all seven cases.
- `golden_bytes_detect_blob_and_membership_corruption`: mutating a blob byte or
  removing a blob from `mixed/recording.hex` produces a wire and digest mismatch.

Updating an encoder must never automatically rewrite these fixtures; any update
is an intentional wire-contract change.

## Allowed substitutions and headers

- **Origins**: only the `https://uploads.invalid` prefix in `response.json` is
  replaced with the local `wiremock` origin; paths and query strings are
  preserved verbatim. Bearer tokens and `capability=fixed-v1` query values are
  inert test literals.
- **Prepare liveness fields**: before comparing the POST body against
  `prepare.json`, the test asserts that `producer_session_id` is a valid v4
  UUID, `liveness_sequence > 0`, and `state == "RUNNING"`, then substitutes only
  `producer_session_id` and `liveness_sequence`. No other fields are normalized.
- **Prepare headers**: POST `/v1/recordings/07070707070707070707070707070707/uploads:prepare`
  (no query string) must send single-valued `authorization: Bearer golden-prepare-token`,
  `content-type: application/json`, and
  `idempotency-key: 07070707070707070707070707070707:1`.
- **PUT headers**: PUT requests must omit `authorization` and `idempotency-key`,
  include every single-valued header required by `puts.json` (including
  `content-type: application/x-protobuf`), and match `content-length` to the
  exact decoded envelope length. The `inline` case additionally requires
  `x-amz-content-sha256: UNSIGNED-PAYLOAD`.

## Verification

From `baml_language`:

```sh
cargo test --locked -p btel_bcs --test golden_uploads
```

To print current source encodings from `RecordingBuilder` and `SnapshotPool`
without modifying any fixture:

```sh
cargo test --locked -p btel_bcs --test golden_uploads \
  print_source_encodings -- --ignored --nocapture
```

To inspect an envelope independently with `protoc` (with `PROTOC` pointing to a
`protoc` binary and `jq`/`xxd` available), from `baml_language/crates/btel_bcs`:

```sh
schema="$(dirname "$(cargo metadata --format-version 1 --locked |
  jq -r '.packages[] | select(.name == "btel-core") | .manifest_path')")/proto"
xxd -r -p tests/fixtures/cloud-v1/mixed/recording.hex |
  "$PROTOC" --decode=btel.upload.v1.UploadEnvelope -I "$schema" upload/v1.proto
```

Embedded `recording_file` and `blob` fields are opaque exact bytes (the
recording encoder may intentionally emit nonminimal container-length varints).

The adjacent [`heartbeat/`](heartbeat/README.md) fixtures cover producer
liveness states and duplicate/out-of-order observations via
`tests/golden_heartbeat.rs`.
