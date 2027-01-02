enum RetrySafety {
    Safe,
    Unknown,
    Unsafe,
}

interface Failure {
    function retry_safety(self) -> RetrySafety throws never;
}

/// The closed error channel of the client surface: every typed failure the
/// stack can produce, the deadline signal that must survive each boundary
/// untouched, and schema-compilation failures from output-format rendering.
/// `throws unknown` is not used on this surface; stored callback positions
/// declare this alias explicitly (TYPE_SYSTEM.md rule 5) and parameter
/// positions infer per call site.
///
/// Cancellation is absent by construction: `baml.panics.Cancelled` is a panic,
/// so it unwinds past this channel rather than travelling in it. It reaches a
/// caller only through an arm that names it.
type InvokeError = Failure
    | baml.errors.Timeout
    | baml.errors.UnknownError
    | reflect.errors.CompilationError;

/// Every raw type the client stack is known to raise before classification.
/// This union is deliberately CLOSED: when a new throw appears anywhere in
/// the provider stack, the call into `normalize` stops compiling and the new
/// type must be added here with an explicit classification below.
type RaisedInClient = InvokeError
    | baml.errors.InvalidArgument
    | reflect.errors.InvalidArgument
    | baml.errors.Io
    | baml.errors.ParseError
    | baml.json.SerializationError
    | baml.json.ParseError
    | baml.json.DecodeError
    | baml.errors.AccessError
    | baml.errors.Unsupported;

/// The classifying gate at every client boundary. Nothing is wrapped in
/// UnknownError here: each raw infrastructure type maps to a typed Failure,
/// and UnknownError only passes through when a host boundary already
/// produced one. Classifications:
///   InvalidArgument / ParseError / baml.json.SerializationError / AccessError /
///   Unsupported -> InvalidRequest
///     (request construction or client configuration bug; not retryable)
///   Io -> NetworkFailure (transport-adjacent; safely retryable)
///   baml.json.ParseError / baml.json.DecodeError -> InvalidResponse
///     (malformed provider wire payload)
///   Timeout / CompilationError / Failure / UnknownError -> as-is
function normalize(own error: RaisedInClient) -> InvokeError throws never {
    match (own error) {
        own failure: Failure => failure,
        own unknown_error: baml.errors.UnknownError => {
            // A host boundary may have wrapped a genuinely typed Failure;
            // `from<Failure>` unwraps exactly that case (and never
            // double-wraps), so typedness survives the host round-trip.
            baml.errors.UnknownError.from<Failure>(own unknown_error)
        },
        own timeout: baml.errors.Timeout => timeout,
        own compilation: reflect.errors.CompilationError => compilation,
        borrow invalid: baml.errors.InvalidArgument => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: invalid.message,
                raw_body: null,
            }
        },
        borrow invalid: reflect.errors.InvalidArgument => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: invalid.message,
                raw_body: null,
            }
        },
        borrow parse: baml.errors.ParseError => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: parse.message,
                raw_body: null,
            }
        },
        borrow serialize: baml.json.SerializationError => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: serialize.message,
                raw_body: null,
            }
        },
        borrow access: baml.errors.AccessError => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: access.message,
                raw_body: null,
            }
        },
        borrow unsupported: baml.errors.Unsupported => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: unsupported.message,
                raw_body: null,
            }
        },
        borrow io: baml.errors.Io => {
            NetworkFailure {
                status_code: null,
                provider: "client",
                detail: io.message,
                raw_body: null,
            }
        },
        borrow json_parse: baml.json.ParseError => {
            InvalidResponse {
                provider: "client",
                message: json_parse.message,
                raw_body: null,
                status_code: null,
            }
        },
        borrow json_decode: baml.json.DecodeError => {
            InvalidResponse {
                provider: "client",
                message: json_decode.message,
                raw_body: null,
                status_code: null,
            }
        },
    }
}

/// Kept as a named boundary for the invoke-path call sites; identical gate.
function normalize_invoke(own error: RaisedInClient) -> InvokeError throws never {
    normalize(own error)
}

class RateLimited {
    provider: string,
    retry_after_ms: int?,
    status_code: int?,
    raw_body: string?,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class NetworkFailure {
    provider: string,
    detail: string,
    status_code: int?,
    raw_body: string?,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class InvalidRequest {
    provider: string,
    status_code: int?,
    detail: string,
    raw_body: string?,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// A user expression inside a prompt template threw while rendering (for
/// example `${value.to_json()}`). The original error rides `cause`; prompt
/// rendering is deterministic and nothing has been sent, so retrying without
/// changing the input cannot succeed — but nothing committed either.
class PromptRenderError {
    message: string,
    cause: unknown,
    implements baml.Clone {
        function clone(self) -> Self throws never {
            own cloned_cause: unknown = match (self.cause) {
                borrow c: baml.Clone => c.clone(),
                _ => self.cause.to_string(),
            };
            PromptRenderError {
                message: self.message,
                cause: own cloned_cause,
            }
        }
    }
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// A request preview cannot represent this input without performing the I/O
/// that the preview API explicitly forbids (for example, downloading a URL
/// for a provider that has no URL wire form).
class PreviewUnsupported {
    provider: string,
    detail: string,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class Refused {
    provider: string,
    reason: string,
    raw_body: string?,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// The model's output does not fit the requested output schema.
/// `raw_output` is the model output; `message` preserves the parser diagnostic
/// when available. Malformed provider envelopes raise InvalidResponse instead.
class ParseFailed {
    provider: string,
    raw_output: string,
    message: string?,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// A provider response or event does not conform to its wire format.
/// This is distinct from model output that fails the requested output schema.
class InvalidResponse {
    provider: string,
    message: string,
    raw_body: string?,
    status_code: int?,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// The provider explicitly reported a failure in a valid response or event.
/// Native error metadata is retained without inventing an HTTP status for an
/// in-band error. Retry policy can distinguish transient from permanent errors.
class ProviderError {
    provider: string,
    message: string,
    error_type: string?,
    error_code: string?,
    raw_body: string?,
    status_code: int?,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// The provider completed a turn with a terminal reason that is not a valid
/// successful completion. This stays distinct from ParseFailed: the response
/// may be syntactically valid but incomplete because the model exhausted its
/// output budget. Host SDKs can map MaxTokens to their legacy `length` finish
/// reason without treating it as a schema-validation failure.
class FinishReasonError {
    provider: string,
    finish_reason: root.content.StopReason,
    raw_output: string,
    implements baml.Clone {
        function clone(self) -> Self throws never {
            FinishReasonError {
                provider: self.provider,
                finish_reason: self.finish_reason,
                raw_output: self.raw_output,
            }
        }
    }
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// The runner hit its step budget. Unlike the client-layer failures above,
/// this is thrown AFTER turns were committed to the journal — and any tools
/// those turns called have already run. Local state advanced, so a blind
/// replay is not safe.
class StepBudgetExceeded {
    steps: int,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Unsafe
        }
    }
}

/// A tool failed and the run was configured to raise. Thrown after the
/// ToolFailed event is on the record, and a tool is arbitrary user code that
/// may have committed effects before it failed — so this is never blind-
/// replayable, whatever the underlying `cause` reports.
class ToolFailedError {
    id: string,
    name: string,
    message: string,
    cause: Failure?,
    implements baml.Clone {
        function clone(self) -> Self throws never {
            own cloned_cause: Failure? = match (self.cause) {
                borrow c: Failure => match (c) {
                    borrow cl: baml.Clone => match (own cl.clone()) {
                        own f: Failure => f,
                        _ => null,
                    },
                    _ => null,
                },
                null => null,
            };
            ToolFailedError {
                id: self.id,
                name: self.name,
                message: self.message,
                cause: own cloned_cause,
            }
        }
    }
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Unsafe
        }
    }
}

/// The selected client cannot stream: it does not implement
/// ai.StreamingClient. Thrown by ai.from_spec when the spec's default
/// client lacks the capability (an explicit override is caught at the call
/// site by its StreamingClient type).
class StreamingUnsupported {
    requested_model: string,
    implements baml.Clone {}
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

/// HTTP status -> classified failure. The classifier attaches the body it
/// received as raw_body, so a failure always carries what the provider said.
///
/// `headers` is the response's header map when the caller has it (ai.wire.send_as
/// passes `resp.headers`); it is what fills RateLimited.retry_after_ms. It
/// defaults to null so a caller that only has a status and a body still compiles
/// — such a call just cannot report a retry delay.
function classify_http(
    provider: string,
    status_code: int,
    body: string,
    headers: map<string, string>? = null,
) -> Failure {
    if (status_code == 429) {
        RateLimited {
            provider: provider,
            retry_after_ms: root.internal._retry_after_ms(headers),
            status_code: status_code,
            raw_body: body,
        }
    } else if (status_code == 408 || status_code >= 500) {
        NetworkFailure {
            provider: provider,
            detail: `http ${status_code}`,
            status_code: status_code,
            raw_body: body,
        }
    } else {
        InvalidRequest {
            provider: provider,
            status_code: status_code,
            detail: `http ${status_code}`,
            raw_body: body,
        }
    }
}
