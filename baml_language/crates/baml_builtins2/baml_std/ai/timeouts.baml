/// The four deadlines of one LLM request attempt. Each retry or fallback
/// attempt starts its own clocks.
///
/// A zero or negative `Duration` means no limit, on any field.
///
/// ```baml
/// let client = openai.ChatClient.new(
///     model = "gpt-4o-mini",
///     timeout = ai.LlmTimeoutOptions {
///         timeout: baml.time.Duration.from_seconds(120),
///         connect_timeout: baml.time.Duration.from_seconds(10),
///         first_token_timeout: baml.time.Duration.from_seconds(30),
///         stream_token_timeout: baml.time.Duration.from_seconds(10),
///     },
/// );
/// ```
class LlmTimeoutOptions {
    /// End-to-end total for one attempt, connecting included. Forwarded to the
    /// underlying `baml.http.send` / `baml.http.send_sse`. `null` is 5 minutes.
    timeout: baml.time.Duration?,
    /// Limit on establishing the connection. `null` is 10 seconds.
    connect_timeout: baml.time.Duration?,

    /// Streaming only: limit on receiving the first non-empty content delta
    /// (text, reasoning or tool input). Starts when the request attempt is
    /// dispatched, so it includes connecting, sending the request and waiting
    /// for response headers. Keep-alives, response metadata and empty deltas
    /// do not end it. `null` is not enforced.
    first_token_timeout: baml.time.Duration?,

    /// Streaming only: limit on the time between non-empty content deltas.
    /// Starts once the first non-empty content delta has arrived, and only
    /// another one resets it. `null` is not enforced.
    stream_token_timeout: baml.time.Duration?,

    implements baml.Clone {}

    function _resolve(timeout: baml.time.Duration | LlmTimeoutOptions | null) -> LlmTimeoutOptions
        throws never
    {
        match (timeout) {
            borrow options: LlmTimeoutOptions => LlmTimeoutOptions {
                timeout: _clone_opt_duration(options.timeout),
                connect_timeout: _clone_opt_duration(options.connect_timeout),
                first_token_timeout: _clone_opt_duration(options.first_token_timeout),
                stream_token_timeout: _clone_opt_duration(options.stream_token_timeout),
            },
            borrow total: baml.time.Duration => {
                LlmTimeoutOptions {
                    timeout: baml.time.Duration.from_nanoseconds(total.to_nanoseconds()),
                    connect_timeout: null,
                    first_token_timeout: null,
                    stream_token_timeout: null,
                }
            },
            null => {
                LlmTimeoutOptions {
                    timeout: null,
                    connect_timeout: null,
                    first_token_timeout: null,
                    stream_token_timeout: null,
                }
            },
        }
    }

    function _apply(self, own request: baml.http.Request) -> baml.http.Request throws never {
        request.timeout = _clone_opt_duration(self.timeout);
        request.connect_timeout = _clone_opt_duration(self.connect_timeout);
        request
    }
}

function _clone_opt_duration(d: baml.time.Duration?) -> baml.time.Duration? throws never {
    if borrow value: baml.time.Duration = d {
        baml.time.Duration.from_nanoseconds(value.to_nanoseconds())
    } else {
        null
    }
}
