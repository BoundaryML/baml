/// OpenRouter's chat-completions gateway.
///
/// A plain bearer-auth chat-completions endpoint at
/// `https://openrouter.ai/api/v1`, keyed by OPENROUTER_API_KEY. Model ids are
/// namespaced by upstream provider ("openai/gpt-4o-mini",
/// "anthropic/claude-3.5-sonnet", …).
///
/// App-attribution headers are not a special option: pass them through the
/// ordinary `headers` field —
/// `headers = {"HTTP-Referer": "https://myapp.com", "X-Title": "My App"}`.
/// OpenRouter-specific body fields (`provider`, `route`, `transforms`) go
/// through `request_body`.
class OpenRouterClient {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,

    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,

    temperature: float?,
    max_tokens: int?,
    top_p: float?,
    stop: string[]?,
    seed: int?,
    // Record request/response bodies (and raw SSE events) on the ModelCall wire
    // records delivered through on_event. Status, headers, and timing are
    // always recorded; this flag only gates the bodies.
    capture_wire: bool,
    // The deadlines of one request attempt: a Duration is the end-to-end
    // total; ai.LlmTimeoutOptions also sets the connect, first-token and
    // stream-token limits. Null is the default: 5 minutes total, 10 seconds
    // to connect. Browser/Wasm does not enforce the transport limits.
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    /// Creates a client. Construction reads no environment variable, so
    /// declaring one is always safe; credentials and endpoints resolve when a
    /// request is built.
    function new(
        model: string,
        own api_key: ai.Credential? = null,
        own base_url: ai.Credential? = null,
        own request_body: baml.json.json? = null,
        own headers: map<string, string>? = null,
        own query_params: map<string, string>? = null,
        temperature: float? = null,
        max_tokens: int? = null,
        top_p: float? = null,
        own stop: string[]? = null,
        seed: int? = null,
        capture_wire: bool = true,
        own timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
    ) -> OpenRouterClient {
        OpenRouterClient {
            model: model,
            api_key: own api_key,
            base_url: own base_url,
            request_body: own request_body,
            headers: own headers,
            query_params: own query_params,
            temperature: temperature,
            max_tokens: max_tokens,
            top_p: top_p,
            stop: own stop,
            seed: seed,
            capture_wire: capture_wire,
            timeout: own timeout,
        }
    }

    /// The request-time credential: the explicit value, else
    /// `OPENROUTER_API_KEY`. Null is reported as a configuration error when
    /// the request is built.
    function resolved_api_key(self) -> string? {
        ai.wire.resolve_credential(self.api_key, "OPENROUTER_API_KEY")
    }

    /// The request-time base URL, or `https://openrouter.ai/api/v1`.
    function resolved_base_url(self) -> string {
        ai.wire.resolve_credential(self.base_url, null) ?? "https://openrouter.ai/api/v1"
    }

    /// The provider record: everything the shared chat core needs to know
    /// about this endpoint.
    function compat(self) -> root.internal.ChatCompat {
        root.internal.ChatCompat.new(
            provider = self.provider(),
            base_url = self.resolved_base_url(),
            api_key_env = "OPENROUTER_API_KEY",
            api_key_required = true,
        )
    }

    /// The per-request parameters handed to the shared chat core.
    ///
    /// # Parameters
    ///
    /// - `preview`: omit the credential, for rendering a request without
    ///   sending it.
    function params(self, preview: bool = false) -> root.internal.ChatParams {
        root.internal.ChatParams.new(
            model = self.model,
            api_key = if (preview) {
                null
            } else {
                self.resolved_api_key()
            },
            temperature = self.temperature,
            max_tokens = self.max_tokens,
            top_p = self.top_p,
            stop = self.stop.clone(),
            seed = self.seed,
            headers = self.headers.clone(),
            query_params = self.query_params.clone(),
            request_body = self.request_body.clone(),
        )
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "openrouter"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal
                .chat_preview(self.compat(), self.params(preview = true), input) catch_all (e) {
                    _ => throw ai.errors.normalize(own e),
                }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.chat_invoke(
                self.compat(),
                self.params(),
                input,
                capture_wire = self.capture_wire,
                timeout_options = ai.LlmTimeoutOptions._resolve(self.timeout),
            ) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(own e),
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            root.internal.chat_invoke_stream(
                self.compat(),
                self.params(),
                input,
                capture_wire = self.capture_wire,
                timeout_options = ai.LlmTimeoutOptions._resolve(self.timeout),
            ) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(own e),
            }
        }
    }
}
