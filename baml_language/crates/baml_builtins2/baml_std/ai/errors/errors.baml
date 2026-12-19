enum RetrySafety {
    Safe,
    Unknown,
    Unsafe,
}

interface Failure {
    function retry_safety(self) -> RetrySafety throws never;
}

type InvokeError = Failure
    | baml.errors.Timeout
    | baml.errors.UnknownError
    | reflect.errors.CompilationError;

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

function normalize(error: RaisedInClient) -> InvokeError throws never {
    match (error) {
        let failure: Failure => failure,
        let unknown_error: baml.errors.UnknownError => {
            baml.errors.UnknownError.from<Failure>(unknown_error)
        },
        let timeout: baml.errors.Timeout => timeout,
        let compilation: reflect.errors.CompilationError => compilation,
        let invalid: baml.errors.InvalidArgument => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: invalid.message,
                raw_body: null,
            }
        },
        let invalid: reflect.errors.InvalidArgument => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: invalid.message,
                raw_body: null,
            }
        },
        let parse: baml.errors.ParseError => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: parse.message,
                raw_body: null,
            }
        },
        let serialize: baml.json.SerializationError => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: serialize.message,
                raw_body: null,
            }
        },
        let access: baml.errors.AccessError => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: access.message,
                raw_body: null,
            }
        },
        let unsupported: baml.errors.Unsupported => {
            InvalidRequest {
                provider: "client",
                status_code: null,
                detail: unsupported.message,
                raw_body: null,
            }
        },
        let io: baml.errors.Io => {
            NetworkFailure {
                status_code: null,
                provider: "client",
                detail: io.message,
                raw_body: null,
            }
        },
        let json_parse: baml.json.ParseError => {
            InvalidResponse {
                provider: "client",
                message: json_parse.message,
                raw_body: null,
                status_code: null,
            }
        },
        let json_decode: baml.json.DecodeError => {
            InvalidResponse {
                provider: "client",
                message: json_decode.message,
                raw_body: null,
                status_code: null,
            }
        },
    }
}

function normalize_invoke(error: RaisedInClient) -> InvokeError throws never {
    normalize(error)
}

class RateLimited {
    provider: string,
    retry_after_ms: int?,
    status_code: int?,
    raw_body: string?,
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
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class PromptRenderError {
    message: string,
    cause: unknown,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class PreviewUnsupported {
    provider: string,
    detail: string,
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
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class ParseFailed {
    provider: string,
    raw_output: string,
    message: string?,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class InvalidResponse {
    provider: string,
    message: string,
    raw_body: string?,
    status_code: int?,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class ProviderError {
    provider: string,
    message: string,
    error_type: string?,
    error_code: string?,
    raw_body: string?,
    status_code: int?,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class FinishReasonError {
    provider: string,
    finish_reason: root.content.StopReason,
    raw_output: string,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

class StepBudgetExceeded {
    steps: int,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Unsafe
        }
    }
}

class ToolFailedError {
    id: string,
    name: string,
    message: string,
    cause: Failure?,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Unsafe
        }
    }
}

class StreamingUnsupported {
    requested_model: string,
    implements Failure {
        function retry_safety(self) -> RetrySafety {
            RetrySafety.Safe
        }
    }
}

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
