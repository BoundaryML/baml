# Cloud v1 contract fixtures

The cloud envelope, protobuf package, and JSON protocol remain v1. Embedded
snapshots use CAS blob format v6 and snapshot hash format v6; `cloud-v1` names
the outer protocol, not the embedded CAS version.

Proposed client contract examples for sharing with BCS. **Not yet approved by
BCS.** These are independent scenarios, not successive requests in one recording.
They deliberately reuse a fixed recording ID and file sequence.

## Upload cases

| Directory | Candidates | Expected physical PUTs |
| --- | --- | --- |
| `inline` | Scalar 10 inline | Recording with one CAS object |
| `batch` | Scalars 10, 11 in one batch | Recording without CAS; batch with both objects in order |
| `standalone` | Scalar 10 standalone | Recording without CAS; one standalone CAS envelope |
| `all-skip` | Scalars 10 through 14 already available | Recording without CAS; all three CAS-only targets removed |
| `mixed` | Inline 10, batch 11, skip 12, standalone 13, skip 14 | Recording with 10; batch with 11; standalone 13 |
| `expired` | Scalar 10 inline | None: target URL expired, despite a future plan expiration |
| `recording-only` | Zero candidates | Recording without CAS |

The mixed case removes candidate 2 from a nonempty batch and removes the separate
batch target containing only candidate 4. All four dispositions coexist.
`all-skip` also prunes the inline member but must still upload the recording.

Each case contains:

- `prepare.json`: exact JSON value expected from the prepare POST. Object-key
  order and whitespace are not significant; array order and all fields are.
- `response.json`: fixed authored server JSON, served with HTTP 200. It is never
  generated from the incoming client request.
- `puts.json`: prepare path and headers, and each expected PUT's upload ID, path,
  query, headers, body filename, byte length, and lowercase SHA-256.
- `*.hex`: exact protobuf `CloudUploadEnvelope` bytes as lowercase hex text.
  Lengths and SHA-256s refer to decoded bytes, not the hex text or trailing LF.

`expired/puts.json` has no uploads. Its `forbidden_body` describes the envelope
that must never reach HTTP. The test expects `DeliveryError::Expired` and zero
PUTs. Normal expirations are fixed at 4102444800000 (2100-01-01 UTC); the expired
target is fixed at 1. No test sleeps until expiration or substitutes the clock.

Recording and CAS targets may upload independently. Tests match PUTs by path and
upload ID, never arrival order. Each admitted snapshot pool has zero owners after
delivery drains, including expiration and all-skip.

## Sources and provenance

`sources/manifest.json` freezes real source encodings, not invented CAS
bytes: five `SnapshotPool` scalar integer values 10 through 14, their v3
CAS IDs, CAS v3 blobs, lengths, and SHA-256s. `golden_uploads.rs` constructs
these structured owners again and compares the exact source encodings.

Recordings were initially sealed by the real `RecordingBuilder`, with recording
ID `[7; 16]`, sequence 1, one aggregate count, and zero, one, two, or five
`FunctionSpanCompletionOk` value captures. Each recording references exactly its
case's offered snapshot IDs, including IDs the server skips. Scalar snapshots are
completion values, not function-argument captures. The zero-candidate recording
contains no snapshot references. These are recording fragments: definition and
thread/clock metadata need not be in the same file.

The query-reader integration advances the recording header from 2.0 to 2.1
for optional argument-layout metadata. These fixtures include that minor-version
field: each source recording gained exactly the two bytes `10 01` and its header
length changed from 20 to 22. All other embedded recording bytes and all CAS
bytes/IDs are unchanged. Recording envelopes were independently re-encoded with
the vendored `protoc`; their lengths/digests and the prepare metadata were updated
accordingly. Server plans, dispositions and CAS-only envelopes are unchanged.

Source maps and error evidence advance the header from 2.1 to 2.2. Each source
recording changed exactly one byte: the header's `10 01` became `10 02`. No
length changed. Error-free recordings carry no error section, so nothing else
moved. Recording and envelope digests and the prepare metadata were updated to
match; server plans, dispositions and CAS bytes are unchanged.

Aggregate outcome counts add `AggregateDelta.outcomes` (field 5) without a minor
bump. Readers detect it by presence. The recorder always writes it, even when
both counters are zero, so each source recording's single aggregate entry gained
exactly the two bytes `2a 00`, and the aggregate batch and entry lengths each grew
by two (`22 04 0a 02` became `22 06 0a 04`). All other recording bytes and all
CAS bytes/IDs are unchanged. Each recording envelope changed only in its embedded
recording and that field's length varint. It decodes and re-encodes to the same
bytes with the vendored `protoc`. Envelope lengths/digests and the prepare
metadata were updated to match. Server plans, dispositions and CAS-only envelopes
are unchanged.

The integration-test binary reserves telemetry IDs once and asserts exact numeric
IDs 1 through 6. Thread/parent ID is 1, completion IDs are 2 through 6, call-path
ID is 7, and entered/exited ticks are 100/200. No machine clock epoch, random span
ID, or capture-time timestamp is embedded in the source bytes. The private
`TelemetryId` API is respected; no unsafe IDs are manufactured.

Packaging is explicitly supplied to `BcsDelivery`, not selected using the
publisher's default size thresholds. Standalone proposals therefore carry
`LARGE` even for these small test scalars. That classification is a packaging
policy hint, not an exact blob length. This keeps examples small without inventing
an alternate CAS encoding.

Initial prepare metadata was authored from the frozen source lengths/IDs/digests
and explicit proposed membership. Server plans and dispositions were authored
separately as fixed tables. Expected envelope bytes were generated using vendored
`protoc-bin-vendored` crate 3.2.0 (compiler `libprotoc 31.1`,
`protoc --encode=btel.cloud.v1.CloudUploadEnvelope`)
against `../bcs_api/proto/cloud.proto`, supplying the frozen recording/CAS bytes and authored
plan/upload IDs. They were also decoded using that schema. No production cloud
envelope encoder or incoming HTTP request produced the expected envelopes. That schema is now
`btel-core`'s `proto/upload/v1.proto` (`btel.upload.v1.UploadEnvelope`), with the same field
numbers, so the bytes are unchanged.

The CAS v2 refresh used the manual source-inspection command below to reseal the
same recording identities and scalar values with v2 snapshot IDs. Prepare
metadata and embedded blob headers now advertise v2. Envelopes were regenerated
independently with the same vendored `protoc`, then decoded and re-encoded for
byte equality. Source and envelope SHA-256s changed; all byte lengths remained
unchanged. Server response plans, dispositions, placement, and headers did not
change. The zero-candidate recording and its envelope remain byte-identical.

Merging the CAS v2 refresh with the header 2.2 and aggregate outcome changes
above regenerated the sources with the source-inspection command. CAS blobs and
snapshot IDs equal the v2 refresh byte for byte. Each recording equals the v2
refresh's recording with the header and outcome bytes described above, and it
equals the header 2.2 recording with each snapshot ID replaced by its v2 ID.
Recording envelopes were re-encoded with the same vendored `protoc` from the v2
refresh's envelopes, replacing only `recording_file`. They decode and re-encode
to the same bytes. Only recording and recording-envelope lengths and digests
changed in prepare and puts metadata; lengths equal the header 2.2 fixtures.
Server plans, dispositions and CAS-only envelopes are the v2 refresh's.

The hash-stream refresh (still format 3, before any release of it) changed how
a blob's ID is computed: one XXH3-128 stream over the blob's content in encoding
order instead of a digest per object and per sequence. Blob bytes are identical
apart from the 16-byte ID field, recording lengths are unchanged, and every
envelope, prepare body and put manifest was regenerated by the same procedure
as the CAS v3 refresh below.

The CAS v3 refresh regenerated the sources with the source-inspection command.
Each scalar is still one blob per capture; its v3 blob adds a four-byte child
count and a four-byte object count in place of v2's limited flag and object
count, so every blob grew from 43 to 46 bytes, and its ID changed with the new
hash format. Each recording equals its predecessor with each snapshot ID replaced
by its v3 ID; no recording length changed. Every envelope was parsed with a
minimal wire decoder, rebuilt with the new recording and CAS bytes, encoded with
the vendored `protoc`, then decoded and re-encoded for byte equality. Prepare
metadata advertises format 3 and the new IDs and recording digests; put lengths
and digests follow the new bodies. Envelopes carrying CAS objects grew by three
bytes per object (batch.hex with two objects by six). Server response plans,
dispositions, placement, headers and the zero-candidate recording and envelope
are unchanged.

The logical-size refresh adds `CasObject.logical_bytes_approx_v1` (field 5) with value
16 for every scalar int64 fixture (eight-byte type ID plus eight-byte value).
Upload envelopes grow by two bytes per CAS object; their lengths and SHA-256s follow those bodies. Recording bytes, CAS
blob bytes, IDs, blob digests, prepare requests, and server plans are unchanged.

The CAS v5 refresh (recorded class and enum definitions) regenerated the sources
from what the client sends. Only blob IDs, the version, blob bytes and the
values derived from them changed; server plans and dispositions are unchanged.
Merging it with the logical-size refresh re-encoded each v5 envelope with the
vendored `protoc`, adding `logical_bytes_approx_v1: 16` to every CAS object. The
same edit applied to the v4 envelopes reproduces the logical-size refresh byte
for byte. Put lengths and SHA-256s follow the new bodies.

The CAS v6 refresh (redacted values) changed no length. Each scalar blob differs
from its v5 blob only in its header version and its ID, and each recording only
in the snapshot IDs it names, so every envelope keeps its structure: the sources
were regenerated with the source-inspection command, and in every envelope,
prepare body and put manifest each v5 recording, blob, blob SHA-256 and snapshot
ID was replaced by its v6 counterpart, and each CAS object's
`snapshot_format_version` 5 by 6. Put SHA-256s follow the new bodies. The
zero-candidate recording, server plans and dispositions are unchanged.

Tests independently check envelope version, IDs, ordered membership, recording
presence and exact source bytes, CAS format version and exact blob bytes, each
blob SHA-256, and whole-envelope length/SHA-256. Corruption sensitivity tests
change a blob byte or remove a member and require a mismatch against the frozen
body. Updating an encoder must not automatically rewrite these fixtures.

## Allowed substitutions and headers

Only `https://uploads.invalid` is replaced by a wiremock localhost origin.
Paths and queries are preserved. Bearer strings and capabilities are inert
fixture literals, not credentials.

Before comparing prepare JSON, the test validates that the actual producer
session is a v4 UUID and its sequence is positive, then substitutes only
`producer_session_id` and `liveness_sequence` with the fixed fixture values.
The prepare is observed before calling `finish`, so `state` must be exactly
`RUNNING`; it is not normalized. No candidate, membership, plan/upload ID,
digest, or body bytes are normalized.

Prepare requires the fixed bearer, JSON content type, and
`07070707070707070707070707070707:1` idempotency key. PUTs have no BCS authorization
or idempotency header. Required headers have exactly one value; content length
equals the fixed body length. The inline response also requires
`x-amz-content-sha256: UNSIGNED-PAYLOAD`, which can be signed before serialization
without binding an unknown whole-body digest. Other targets exercise the default
protobuf content type.

## Verification

From `baml_language`:

```sh
cargo +1.100.0 test --locked -p btel_bcs --test golden_uploads
```

To inspect current source encodings without overwriting any golden:

```sh
cargo +1.100.0 test --locked -p btel_bcs --test golden_uploads \
  print_source_encodings -- --ignored --nocapture
```

For independent protobuf inspection, from `crates/btel_bcs`, set `PROTOC` to the
vendored binary for your platform. The schema ships in the `btel-core` crate:

```sh
schema="$(dirname "$(cargo metadata --format-version 1 |
  jq -r '.packages[] | select(.name == "btel-core") | .manifest_path')")/proto"
xxd -r -p tests/fixtures/cloud-v1/mixed/recording.hex |
  "$PROTOC" --decode=btel.upload.v1.UploadEnvelope -I "$schema" upload/v1.proto
```

Decode then re-encode an envelope with the same schema to check its outer wire
encoding. Embedded recording/CAS payloads must remain opaque exact bytes; the
recording encoder may intentionally use nonminimal container-length varints.

The adjacent `heartbeat` fixtures cover sender states and duplicate/out-of-order
observations separately from upload correctness.
