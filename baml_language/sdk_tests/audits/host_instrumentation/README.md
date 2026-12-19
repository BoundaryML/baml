# Local Host Instrumentation Audit

End-to-end audit suite that runs instrumented Python and TypeScript (Node) SDK
code through the native bridges, awaits runtime shutdown, and verifies exact SQL
query results with `baml-cli local recordings query` across `spans`,
`span_announcements`, `processes`, and `profiler`.

Each test run uses isolated temporary `HOME` and `BAML_HOME` directories, sets
`BOUNDARY_API_KEY=local` and `DO_NOT_TRACK=1` to disable cloud selection, and
executes deterministic local BAML functions. Audit subprocesses write under
`BAML_HOME=<tmp>/config/.baml` and query with `--project-dir <tmp>/config`
because local recording discovery is project-relative (`<project-dir>/.baml`).

## Suite layout

- `test_recordings.py`: Runs `python_cases.py` and Node
  `host_recording_audit.test.ts`, then asserts span statuses, captured inputs,
  outputs, errors, execution context propagation, callback span adoption, and
  SQL navigation in both `spans` and `span_announcements`.
- `test_common_types.py`: Runs `python_common_cases.py` and Node
  `host_common_types.test.ts`, then asserts host capture adapters, SQL equality
  between host-captured and native BAML classes/enums, custom capture
  registrations, hostile getter/serializer guards, and capture budget
  truncation.
- `test_shutdown.py`: Runs Python and Node subprocesses directly against the
  native bridges (no generated SDK fixture required) to verify normal exit,
  repeated explicit `shutdown_runtime()` / `shutdownRuntime()`, and nonzero exit
  codes all seal recordings and finalize `processes` and `profiler` rows.

## Reproduce

Run from `baml_language` so the CLI, bridges, and generated fixtures all come
from the same revision. The normal SDK `setup.sh` scripts perform the same build
steps; the commands below build only what this audit needs:

```sh
cargo build -p baml_cli -p bridge_python -p bridge_typescript -p sdk_test_codegen
target/debug/sdk_test_codegen python_pydantic2 typescript

cd sdks/python
uv sync --group dev --no-install-project
VIRTUAL_ENV="$PWD/.venv" .venv/bin/maturin develop
cd ../typescript/bridge_typescript
pnpm install --ignore-workspace --ignore-scripts
pnpm build:debug
cd ../../../sdk_tests/crates/typescript/function_calls/generated
pnpm install --force --ignore-workspace --ignore-scripts
pnpm update @boundaryml/baml-bridge --force --ignore-workspace --ignore-scripts
cd ../../../../..

sdks/python/.venv/bin/python -m pytest -o addopts= \
  sdk_tests/audits/host_instrumentation/test_recordings.py \
  sdk_tests/audits/host_instrumentation/test_common_types.py \
  sdk_tests/audits/host_instrumentation/test_shutdown.py \
  --basetemp target/host-instrumentation-evidence

cargo test -p baml_query_btel --lib --test engine --test context --test host_inputs
```

### Editing Node audit cases

The Node execution fixtures live in:

- `sdk_tests/crates/typescript/function_calls/customizable/host_recording_audit.test.ts`
- `sdk_tests/crates/typescript/function_calls/customizable/host_common_types.test.ts`

`sdk_test_codegen typescript` copies both into
`sdk_tests/crates/typescript/function_calls/generated/node/`. After editing
either file, rerun codegen or copy the updated file into `generated/node/`.

Because Vitest terminates workers without Node's ordinary `beforeExit` event,
these tests await the bridge's private `shutdownRuntime()` helper when
`BAML_HOST_RECORDING_AUDIT=1` is set. Ordinary SDK test runs do not set this
variable.

### Comparing CLI builds and inspecting evidence

By default, the pytest suite invokes `target/debug/baml-cli`. Set
`BAML_AUDIT_CLI` to the absolute path of an alternate `baml-cli` binary and pass
a distinct `--basetemp` to compare query behavior. Each evidence directory
retains process stdout/stderr alongside every SQL query's JSON response
(rows, diagnostics, and seal status). All queries require sealed recordings and
`complete` outcomes unless a test explicitly expects `value_truncated`.

## Span and capture semantics

### Span options and defaults

- `trace.span()` / `trace.span_sync()` (and chained `Options.span()` /
  `Options.span_sync()`) request `inputs`, `output`, and `error` by default.
  Pass `inputs=False` (Python) or `{ inputs: false }` (TypeScript) to opt out of
  input capture. Opting out only withdraws this span's own request: if a BAML
  caller requests inputs, the span still captures them.
- Bare `@trace.instrument` / `@trace.instrument()` (Python) and
  `trace.instrument(body)` (TypeScript) request outputs and errors without
  inputs.
- `trace.empty_span()` / `trace.empty_span_sync()` records a span without
  requesting value capture.
- Ordinary sync and async functions are supported; native sync and async
  generator functions are rejected with `TraceUsageError`. Python supports
  decorating instance methods, `@classmethod`, and `@staticmethod`, and rejects
  decorating already-bound methods. TypeScript preserves `this` and accepts
  bound ordinary functions.
- Custom display names passed via `name=` / `{ name }` are retained on the host
  definition; public SQL `span_name` exposes the FQN.

### Default value capture

Generated BAML classes (including generic classes) and Python generated enums
record nominal type tags matching native BAML captures so SQL equality works
between host and BAML spans. Node enum members are plain strings.

**Python** (`sdks/python/src/baml_bridge/_host_capture.py`, `_error_capture.py`,
`_capture_adapters.py`):

- Builtin scalars and containers: `None`, `bool`, signed 64-bit `int`, finite
  `float`, `str`, `list`, `tuple`, and string-keyed `dict`.
- Pydantic `BaseModel`: copies stored declared fields using serialization
  aliases without invoking `model_dump`, `__iter__`, or field serializers.
- Standard types: `UUID` and `Decimal` as strings, ordinary `Enum` by value,
  `dataclass` stored fields, `set`/`frozenset` as lists, and `bytes`/`bytearray`
  as `{"encoding": "hex", "data": "..."}`.
- Dates: `date` and `datetime` as ISO strings. `timezone` and `ZoneInfo` offsets
  are preserved; naive datetimes have no offset; custom `tzinfo` subclasses stay
  opaque unless registered.
- HTTP summaries (optional `requests` and `httpx` adapters): method, sanitized
  URL, and status code. Credentials, query parameters, fragments, headers, and
  bodies are omitted, and streams are never consumed.
- Exceptions (`BaseException`): `type`, `module`, guarded `str(error)`
  `message`, `args`, `cause`, `context`, `suppress_context`, stored
  `attributes`, `traceback` (up to 64 frames), `exceptions` for
  `BaseExceptionGroup`, and `validation_errors` (without inputs) for Pydantic
  `ValidationError`.

**TypeScript / Node** (`sdks/typescript/bridge_typescript/typescript_src/host_capture.ts`):

- Core JS values using JSON-compatible markers: `{$undefined: true}`,
  `{$hole: true}`, `{$bigint: "..."}`,
  `{$number: "NaN" | "Infinity" | "-Infinity" | "-0"}`,
  `{$symbol: {description, key}}`, and unboxed primitive wrapper objects.
- Collections and binary data: `Map` as `{$map: [[key, value], ...]}`, `Set` as
  `{$set: [...]}`, `Uint8Array`/`Buffer`/`ArrayBuffer`/`SharedArrayBuffer`/
  `DataView` as `{encoding: "hex", data: "..."}`, and other typed arrays as
  `{type, values}`.
- Builtin objects: `RegExp` as `{$regexp: {source, flags, lastIndex}}`, valid
  `Date` as an ISO string, invalid `Date` as `{$date: "invalid"}`, and `URL` /
  fetch `Request` / `Response` using the same sanitized HTTP summary rules.
- Errors: native `Error` subclasses record `type`, `name`, `message`, safe
  `stack`, optional `cause`, `AggregateError.errors`, and stored own data
  `attributes` without running application getters or custom
  `Error.prepareStackTrace`. `DOMException` records `type`, `name`, `message`,
  and `code`.
- Promises, functions, proxies, and weak collections remain opaque.

### Custom projections and budgets

Applications can register synchronous projections for custom types:

```python
@trace.capture_for(MyType)
def capture_my_type(value):
    return {"id": value.id}

# Equivalent: trace.register_capture(MyType, capture_my_type)
```

```typescript
trace.registerCapture(MyType, value => ({ id: value.id }));
// Equivalent: trace.captureFor(MyType)(value => ({ id: value.id }));
```

Async and generator handlers are rejected with `TypeError`. Registrations apply
to subclasses (nearest registered base wins) and replace earlier registrations
for the same type. Generated BAML types and builtin scalars/containers take
precedence; custom registrations can override default adapters (Pydantic, dates,
exceptions, HTTP summaries, etc.). Handler results recursively follow the same
capture rules and affect only trace capture, never application arguments, return
values, or thrown exceptions.

Capture is bounded to depth 8, 512 values, and 64 KiB of UTF-8 text. Cycles and
unsupported objects become opaque (`{"$opaque": "host_value"}`), budget
exhaustion produces explicit truncation (`value_truncated`), and projection
failures produce an opaque observation plus a bounded diagnostic.
