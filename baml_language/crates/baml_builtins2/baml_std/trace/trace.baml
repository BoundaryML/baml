/// Tracing mode for one invocation, not its descendants.
enum Mode {
    Hidden,
    Timing,
    Span,
}

/// Per-invocation capture requests: true requests capture; false and null add
/// no request. Applicable function-policy requests still capture; false is not
/// a privacy veto. Requests do not propagate to descendant invocations.
/// By default, the innermost span a thrown error or a panic escapes records
/// that error, unless it passes `error = false`; the spans the error then
/// unwinds through record only that they failed. `error = true` records it at
/// that span too. An LLM function's default policy requests its inputs,
/// output and error, so `false` and `trace.empty_span()` do not leave them
/// out; use `@trace.redact`, `trace.timing()` or `trace.hidden()`. A cancelled span records only that
/// it was cancelled.
/// `http_bodies = false` in `baml.toml` overrides every option here: no error
/// value is recorded, since an error can quote a response body.
class Capture {
    inputs: bool?,
    output: bool?,
    error: bool?,
}

/// Detached configuration, not resolved tracing policy.
class Settings {
    mode: Mode?,
    capture: Capture,
    context: ContextOptions,
}

/// Detached effective context. Metadata contains no removal markers.
class Context {
    distinct_id: string?,
    metadata: map<string, string | int | float | bool>,
}

/// A detached patch; null metadata values remove keys at invocation entry.
class ContextOptions {
    distinct_id: string?,
    metadata: map<string, string | int | float | bool | null>,
}

/// An opaque, immutable, globally scoped span identity.
/// Equality includes the recording scope, not just its local span number.
/// There is no public constructor, component access, or serialization API.
rust class SpanId {}

/// Immutable, reusable tracing options. Builders leave their receiver unchanged.
rust class Options {
    /// Compose a shallow patch without reading ambient context.
    //baml:trace_passthrough
    function context(
        self,
        metadata: map<string, string | int | float | bool | null> = {},
        distinct_id: string? = null,
    ) -> Options throws never {
        self._context(metadata, distinct_id)
    }

    /// (internal) The native backing `context`; every argument is materialized.
    //rust:allow_object_writes
    rust function _context(
        self,
        metadata: map<string, string | int | float | bool | null>,
        distinct_id: string?,
    ) -> Options throws never

    /// Change only mode. Null restores the function's default mode.
    //rust:allow_object_writes
    rust function mode(self, mode: Mode?) -> Options throws never

    /// Select Span mode and replace all three capture requests, by default
    /// with requests for inputs, output and error, as `trace.span` does.
    function span(self, inputs: bool? = true, output: bool? = true, error: bool? = true) -> Options
        throws never
    {
        self._span(inputs, output, error)
    }

    /// Select Span mode without requesting value capture: the span records
    /// no inputs, no output and no error.
    /// Applicable function-policy requests still capture values.
    function empty_span(self) -> Options throws never {
        self._span(false, false, false)
    }

    //rust:allow_object_writes
    rust function _span(self, inputs: bool?, output: bool?, error: bool?) -> Options throws never

    /// Return a detached snapshot. Mutating it does not change these options.
    //rust:allow_object_writes
    rust function inspect(self) -> Settings throws never

    /// Snapshot these options, select Span mode, and reserve one invocation's ID.
    /// The reservation can cross threads within this runtime, not into another runtime.
    /// Reattaching the same reservation, including through an alias, is an error.
    //rust:allow_object_writes
    rust function reserve(self) -> ReservedSpan throws never
}

/// A single-use reservation. Inspection remains available after attachment.
rust class ReservedSpan {
    //rust:allow_object_writes
    rust function id(self) -> SpanId throws never

    /// Return a detached snapshot of the reserved configuration.
    //rust:allow_object_writes
    rust function inspect(self) -> Settings throws never
}

function options(mode: Mode? = null) -> Options throws never {
    _options(mode)
}

//rust:allow_object_writes
rust function _options(mode: Mode?) -> Options throws never

/// Omit this invocation. Descendants can still be traced.
function hidden() -> Options throws never {
    _options(Mode.Hidden)
}

/// Collect timing and outcome statistics without forcing an individual span.
function timing() -> Options throws never {
    _options(Mode.Timing)
}

/// Record this invocation individually, capturing its inputs, output and error
/// by default: a span asked for by name shows what went in and what came out.
/// Pass `inputs = false`, `output = false` or `error = false` to leave one
/// out, or use `empty_span` to record the invocation alone. A value that must
/// never be recorded is withheld with `@trace.redact` wherever it is captured.
function span(inputs: bool? = true, output: bool? = true, error: bool? = true) -> Options
    throws never
{
    _span(inputs, output, error)
}

/// Record this invocation individually without requesting value capture:
/// the span records no inputs, no output and no error.
/// Applicable function-policy requests still capture values.
function empty_span() -> Options throws never {
    _span(false, false, false)
}

//rust:allow_object_writes
rust function _span(inputs: bool?, output: bool?, error: bool?) -> Options throws never

/// Return this invocation's own span ID, never an ancestor's.
/// Hidden, timing-only, and tracing-disabled invocations return null.
/// Reading the ID does not create or promote a span.
//rust:allow_object_writes
rust function current_span_id() -> SpanId? throws never

/// Apply a context patch to a call. Use an IIFE for a smaller scope:
///
/// ```baml
/// (() -> {
///     log.info("Processing payment")
/// })($trace = trace.context(metadata = { "phase": "payment" }))
/// ```
//baml:trace_passthrough
function context(
    metadata: map<string, string | int | float | bool | null> = {},
    distinct_id: string? = null,
) -> Options throws never {
    _context(metadata, distinct_id)
}

/// (internal) The native backing `context`; every argument is materialized.
//rust:allow_object_writes
rust function _context(
    metadata: map<string, string | int | float | bool | null>,
    distinct_id: string?,
) -> Options throws never

/// Read a detached snapshot of the current invocation, even with tracing off.
//rust:allow_object_writes
rust function current_context() -> Context throws never

/// An invalid span target, parent, or activation of a closed span.
class SpanError {
    message: string,
}

/// An operation whose lifetime the code that starts it owns, instead of one
/// function call's: for work that begins in one call and ends in another, such
/// as a stream that is pulled step by step, or an agent run spanning many
/// model turns. It is a span like a traced function call's, nested under the
/// span active where it starts (or `parent`).
///
/// Start it with `trace.start_span`, run each piece of its work inside it with
/// `run`, and end it once with `finish`, `fail`, `fail_with_context` or
/// `close`. Inputs are captured at creation. The first ending wins; `close`
/// makes no claim about the outcome.
rust class Span {
    //rust:allow_object_writes
    rust function id(self) -> SpanId? throws never

    //rust:allow_object_writes
    rust function is_closed(self) -> bool throws never

    /// Record a successful output and end the operation.
    //rust:allow_object_writes
    rust function finish<T>(self, value: T) -> void throws never

    /// Record an error value and end the operation. Does not throw that value.
    //rust:allow_object_writes
    rust function fail<E>(self, error: E) -> void throws never

    /// Record an error with its existing baml.errors.Context and end the operation.
    //rust:allow_object_writes
    rust function fail_with_context<E>(self, error: E, context: baml.errors.Context) -> void
        throws never

    /// End without asserting success, failure, or cancellation.
    //rust:allow_object_writes
    rust function close(self) -> void throws never

    /// Execute with this operation as the parent, using its context without completing it.
    //baml:trace_passthrough
    function run<T, E>(self, body: () -> T throws E) -> T throws E | SpanError {
        self._activate();
        body()
    }

    /// (internal) Make this operation the active span for the rest of the
    /// calling frame, which `run` scopes to its body.
    //rust:allow_object_writes
    rust function _activate(self) -> void throws SpanError
}

/// Start an operation associated with a name or an existing function value.
/// Creating it does not invoke the function or change the caller's active span.
//baml:trace_passthrough
function start_span(
    target: string | reflect.AnyFunction,
    inputs: map<string, unknown>? = null,
    parent: Span? = null,
    metadata: map<string, string | int | float | bool | null> = {},
    distinct_id: string? = null,
) -> Span throws SpanError {
    _start_span(target, inputs, parent, metadata, distinct_id)
}

/// (internal) The native backing `start_span`; every argument is
/// materialized. The pass-through wrapper adds no span of its own, so the
/// operation nests under the caller's active span, in the caller's context.
//rust:allow_object_writes
rust function _start_span(
    target: string | reflect.AnyFunction,
    inputs: map<string, unknown>?,
    parent: Span?,
    metadata: map<string, string | int | float | bool | null>,
    distinct_id: string?,
) -> Span throws SpanError

/// Internal: read this pass-through invocation's effective tracing controls.
//rust:allow_object_writes
rust function _passthrough() -> Options | ReservedSpan throws never

/// Internal: create the operation using an already-claimed reservation, if any.
//rust:allow_object_writes
rust function _create_span(
    target: string | reflect.AnyFunction,
    inputs: map<string, unknown>,
    config: Options | ReservedSpan,
) -> Span throws SpanError
