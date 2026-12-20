# Tracing

Every `baml run` and `baml test` records what ran, and `baml local recordings query` reads it back (see "Debugging a recorded call" in `baml skill show ai`).

- **Spans and timing.** A recording keeps a call as a *span* or as *timing*. A span is one row of the `spans` table, with its parent, times, status and captured values. A timing call adds to its function's totals in `profiler` and keeps no row and no values. AI functions are spans by default, and other functions are timing. A root call and every `spawn` are spans of type `future`.
- **Make a function a span** with a directive above its declaration: `/// baml:$trace=trace.span`. `trace.empty_span` (a span without values), `trace.timing` and `trace.hidden` are the other choices.
- **Or choose per call.** Every function takes a hidden `$trace` parameter, passed by name: `fee(paid, $trace = trace.span())`. `trace.context(distinct_id = …, metadata = {…})` labels the call and everything it runs; `spans` serves the labels as `context_distinct_id` and `context_metadata['phase']`. Builders chain: `trace.context(…).span()`.
- **What a span captures.** `trace.span()` captures the call's inputs and output (`input_args`, `output_value`). `inputs = false` or `output = false` leaves one out, and `trace.empty_span()` leaves out both. AI functions are the exception: they capture their inputs, output and error by default, and a call-site `false` or `trace.empty_span()` does not turn that off. To keep an AI function's values out of a recording, use `@trace.redact`, or call it with `trace.timing()` or `trace.hidden()`. When a call throws or panics, the innermost span the error escapes records it as `error_value`. An outer span records it again only with `error = true`, and `error = false` passes it to the next span out. An AI function's span is the exception: it records every error that escapes it, whatever its `error` option. A cancelled span records no error. A failed future, a failed root call included, carries the error that escaped it. `http_bodies = false` in `baml.toml` keeps every error value out, since an error can quote a response body. A timing call captures nothing.
- **Keep a value out** with `@trace.redact` on a class field or `@@trace.redact` on a class. A recording holds a marker in its place wherever the value would be captured. Redaction does not follow copies: a value copied out of a redacted field into a plain string or another field is recorded as that copy.

```baml
class Account {
    name: string,
    api_key: string @trace.redact,
}

/// baml:$trace=trace.span
function charge(account: Account, cents: int) -> int {
    cents
}

function fee(cents: int) -> int {
    cents / 100
}

function checkout(account: Account) -> int {
    let paid = charge(account, 500);
    let billing = trace.context(distinct_id = account.name, metadata = {
        "phase": "billing",
    });
    paid + fee(paid, $trace = billing.span())
}

test "checkout charges and adds the fee" {
    let account = Account {
        name: "ann",
        api_key: "sk-1",
    };
    assert.equal(checkout(account), 505);
}
```

`baml describe '$trace'` / `baml describe trace` / `baml describe trace.redact`.
