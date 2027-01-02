/// An argument is out of range or otherwise invalid.
class InvalidArgument {
    message: string,
    implements root.Clone {}
}

/// Thrown when text cannot be parsed into the requested type — e.g.
/// `int.parse("abc")` or `float.parse("")`.
class ParseError {
    message: string,
    implements root.Clone {}
}

/// An I/O operation failed (file, network, etc.).
class Io {
    message: string,
    implements root.Clone {}
}

/// An operation exceeded its time limit.
class Timeout {
    message: string,
    /// The limit that elapsed, when it is known.
    duration: root.time.Duration?,
    /// Which deadline fired: the name of the field or argument that set it.
    /// `baml.http` reports `"timeout"` or `"connect_timeout"`; an LLM client
    /// also reports `"first_token_timeout"` or `"stream_token_timeout"`.
    timeout_type: string,
    implements root.Clone {}
}

/// The requested operation is not supported in this context.
class Unsupported {
    message: string,
    implements root.Clone {}
}

/// Access to a resource was denied.
class AccessError {
    message: string,
    implements root.Clone {}
}

/// A prompt template could not be rendered.
class RenderPrompt {
    message: string,
    implements root.Clone {}
}

/// An LLM client request failed.
class LlmClient {
    message: string,
    implements root.Clone {}
}

class HostCallable {
    message: string,
    class_name: string,
    language: string,
    traceback: string?,
    // Opaque slot carrying the bridge SDK's same-host rehydration handle.
    // Always populated on the wire by the originating bridge — a `HostCallable`
    // with no `_handle` is not a valid BAML value. The originating bridge
    // can resolve the handle back to the original native exception object
    // (same-process round-trip → `raised === caught` identity); foreign
    // runtimes receive the same handle on the wire but their local lookup
    // misses, at which point the host SDK degrades to constructing an
    // exception from the metadata fields above. The fallback is a
    // *lookup-result* concern on the host side, not a wire shape — the
    // field itself is required.
    _handle: root.host.Value,
}

/// A catch-all SDK-boundary failure with no more specific class. Synthesized
/// host-side from `RuntimeError::Other` so a call-setup failure crosses the
/// boundary as structured data rather than a stringified error.
class GenericSdkError {
    message: string,
    implements root.Clone {}
}

/// A BAML compilation failure surfaced at the call boundary. Synthesized
/// host-side from `RuntimeError::Compilation`.
class CompilationError {
    message: string,
    implements root.Clone {}
}

/// A value/type mismatch at the call boundary — a caller passed an argument
/// that doesn't fit the callee's (possibly inferred) type, a generic `TypeVar`
/// could not be inferred and must be specified, or repeat occurrences of a
/// `TypeVar` have no consistent binding. Synthesized host-side from
/// `EngineError::TypeMismatch`; each host SDK surfaces it as its native
/// type-error (Python `TypeError`). The stdlib itself never throws this class
/// from BAML source (reflection's typed reads throw
/// `reflect.errors.TypeMismatch` instead); user code remains free to.
class TypeMismatch {
    message: string,
    implements root.Clone {}
}
