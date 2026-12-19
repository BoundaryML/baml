enum Mode {
    Hidden,
    Timing,
    Span,
}

class Capture {
    inputs: bool?,
    output: bool?,
    error: bool?,
}

class Settings {
    mode: Mode?,
    capture: Capture,
    context: ContextOptions,
}

class Context {
    distinct_id: string?,
    metadata: map<string, string | int | float | bool>,
}

class ContextOptions {
    distinct_id: string?,
    metadata: map<string, string | int | float | bool | null>,
}

rust class SpanId {}

rust class Options {
    //baml:trace_passthrough
    function context(
        self,
        metadata: map<string, string | int | float | bool | null> = {},
        distinct_id: string? = null,
    ) -> Options throws never {
        self._context(metadata, distinct_id)
    }

    //rust:allow_object_writes
    rust function _context(
        self,
        metadata: map<string, string | int | float | bool | null>,
        distinct_id: string?,
    ) -> Options throws never

    //rust:allow_object_writes
    rust function mode(self, mode: Mode?) -> Options throws never

    function span(self, inputs: bool? = true, output: bool? = true, error: bool? = true) -> Options
        throws never
    {
        self._span(inputs, output, error)
    }

    function empty_span(self) -> Options throws never {
        self._span(false, false, false)
    }

    //rust:allow_object_writes
    rust function _span(self, inputs: bool?, output: bool?, error: bool?) -> Options throws never

    //rust:allow_object_writes
    rust function inspect(self) -> Settings throws never

    //rust:allow_object_writes
    rust function reserve(self) -> ReservedSpan throws never
}

rust class ReservedSpan {
    //rust:allow_object_writes
    rust function id(self) -> SpanId throws never

    //rust:allow_object_writes
    rust function inspect(self) -> Settings throws never
}

function options(mode: Mode? = null) -> Options throws never {
    _options(mode)
}

//rust:allow_object_writes
rust function _options(mode: Mode?) -> Options throws never

function hidden() -> Options throws never {
    _options(Mode.Hidden)
}

function timing() -> Options throws never {
    _options(Mode.Timing)
}

function span(inputs: bool? = true, output: bool? = true, error: bool? = true) -> Options
    throws never
{
    _span(inputs, output, error)
}

function empty_span() -> Options throws never {
    _span(false, false, false)
}

//rust:allow_object_writes
rust function _span(inputs: bool?, output: bool?, error: bool?) -> Options throws never

//rust:allow_object_writes
rust function current_span_id() -> SpanId? throws never

//baml:trace_passthrough
function context(
    metadata: map<string, string | int | float | bool | null> = {},
    distinct_id: string? = null,
) -> Options throws never {
    _context(metadata, distinct_id)
}

//rust:allow_object_writes
rust function _context(
    metadata: map<string, string | int | float | bool | null>,
    distinct_id: string?,
) -> Options throws never

//rust:allow_object_writes
rust function current_context() -> Context throws never

class SpanError {
    message: string,
}

rust class Span {
    //rust:allow_object_writes
    rust function id(self) -> SpanId? throws never

    //rust:allow_object_writes
    rust function is_closed(self) -> bool throws never

    //rust:allow_object_writes
    rust function finish<T>(self, value: T) -> void throws never

    //rust:allow_object_writes
    rust function fail<E>(self, error: E) -> void throws never

    //rust:allow_object_writes
    rust function fail_with_context<E>(self, error: E, context: baml.errors.Context) -> void
        throws never

    //rust:allow_object_writes
    rust function close(self) -> void throws never

    //baml:trace_passthrough
    function run<T, E>(self, body: () -> T throws E) -> T throws E | SpanError {
        self._activate();
        body()
    }

    //rust:allow_object_writes
    rust function _activate(self) -> void throws SpanError
}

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

//rust:allow_object_writes
rust function _start_span(
    target: string | reflect.AnyFunction,
    inputs: map<string, unknown>?,
    parent: Span?,
    metadata: map<string, string | int | float | bool | null>,
    distinct_id: string?,
) -> Span throws SpanError

//rust:allow_object_writes
rust function _passthrough() -> Options | ReservedSpan throws never

//rust:allow_object_writes
rust function _create_span(
    target: string | reflect.AnyFunction,
    inputs: map<string, unknown>,
    config: Options | ReservedSpan,
) -> Span throws SpanError
