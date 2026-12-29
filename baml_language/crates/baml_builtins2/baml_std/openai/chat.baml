/// One model turn against OpenAI's Chat Completions API
/// (`POST https://api.openai.com/v1/chat/completions`).
///
/// The sibling of `openai.ResponsesClient`: same provider, older and far more
/// widely-cloned endpoint. Reach for this one when you want chat-completions
/// semantics from OpenAI itself; for any other OpenAI-compatible server use
/// `openai.GenericClient`, `openai.OllamaClient`, `openai.OpenRouterClient` or
/// `openai.AzureClient`, which are the same wire core with different compat
/// flags (`openai/internal/chat.baml`).
class ChatClient {
    model: string,
    // A literal string, `env.NAME` (a late-bound `baml.env.Ref` read at request
    // time), or null to resolve OPENAI_API_KEY at request time. Construction
    // never touches env, so declaring/constructing a client is always safe.
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    // The deadlines of one request attempt: a Duration is the end-to-end
    // total; ai.LlmTimeoutOptions also sets the connect, first-token and
    // stream-token limits. Null is the default: 5 minutes total, 10 seconds
    // to connect. Browser/Wasm does not enforce the transport limits.
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    // Escape hatch: deep-merged into the serialized request as the LAST step.
    // A null value removes a key the client set (`{"max_tokens": null}`).
    request_body: baml.json.json?,
    // Extra request headers. Applied before the credential, so they cannot
    // shadow the endpoint's own auth header.
    headers: map<string, string>?,
    // Extra URL query parameters, percent-encoded.
    query_params: map<string, string>?,

    // First-class sampling parameters. Each is sent only when non-null.
    temperature: float?,
    max_tokens: int?,
    // The replacement for max_tokens on reasoning models (o-series, gpt-5).
    max_completion_tokens: int?,
    top_p: float?,
    stop: string[]?,
    seed: int?,
    // Record request/response bodies (and raw SSE events) on the ModelCall wire
    // records delivered through on_event. Status, headers, and timing are
    // always recorded; this flag only gates the bodies.
    capture_wire: bool,
    /// Hold the model to the output type with OpenAI Structured Outputs: the
    /// request carries a strict JSON Schema of the type as `response_format`,
    /// and the answer is read strictly as JSON rather than parsed leniently.
    ///
    /// The model sees that schema, with every `@description` and `///` on the
    /// type's classes, fields and enum variants, so the prompt need not
    /// include `${ctx.output_format()}`. A prompt that keeps it sends the
    /// schema twice, which is harmless but costs tokens.
    ///
    /// An output type strict mode cannot describe (a map, media, a type with
    /// no JSON form) is rejected before the request is sent, and so is a call
    /// that streams: streaming does not support it yet.
    structured_output: bool,
    /// Fetch a PDF given by URL and send its bytes inline as `file_data`
    /// (true, the default), or send the URL itself (false) as
    /// `{"type": "file", "file": {"type": "input_file", "file_url": <url>, "filename": <name>}}`,
    /// so the endpoint downloads it rather than this client. A PDF that is
    /// already inline (base64, read from a file, a `data:` URL) is sent as
    /// `file_data` either way.
    ///
    /// First-party OpenAI Chat Completions does not accept the URL part, so
    /// leave this true there. Set it false only for an OpenAI-compatible
    /// server that documents PDF URLs: a server that ignores the part drops
    /// the document without an error. This is the counterpart of the legacy
    /// `media_url_handler { pdf "send_url" }` client option.
    inline_pdf_urls: bool,

    /// Creates a client. Construction reads no environment variable, so
    /// declaring one is always safe; credentials and endpoints resolve when a
    /// request is built.
    ///
    /// # Parameters
    ///
    /// - `structured_output`: send OpenAI Structured Outputs and read the
    ///   answer strictly (see the field of the same name). The model sees
    ///   the output type's schema, documentation included, so a prompt need
    ///   not include `${ctx.output_format()}`.
    /// - `inline_pdf_urls`: fetch a PDF URL and send it inline (true), or
    ///   send the URL itself (false; see the field of the same name).
    function new(
        model: string = "gpt-4o-mini",
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        temperature: float? = null,
        max_tokens: int? = null,
        max_completion_tokens: int? = null,
        top_p: float? = null,
        stop: string[]? = null,
        seed: int? = null,
        capture_wire: bool = true,
        structured_output: bool = false,
        inline_pdf_urls: bool = true,
    ) -> ChatClient {
        ChatClient {
            model: model,
            api_key: api_key,
            base_url: base_url,
            timeout: timeout.clone(),
            request_body: request_body.clone(),
            headers: headers.clone(),
            query_params: query_params.clone(),
            temperature: temperature,
            max_tokens: max_tokens,
            max_completion_tokens: max_completion_tokens,
            top_p: top_p,
            stop: stop.clone(),
            seed: seed,
            capture_wire: capture_wire,
            structured_output: structured_output,
            inline_pdf_urls: inline_pdf_urls,
        }
    }

    /// The request-time credential: the explicit value (a literal, or the value
    /// of the variable an `env.NAME` ref points at), else the provider's
    /// canonical variable. Null is reported as a configuration error when the
    /// request is built, naming OPENAI_API_KEY.
    function resolved_api_key(self) -> string? {
        ai.wire.resolve_credential(self.api_key, "OPENAI_API_KEY")
    }

    /// The request-time base URL, or the provider default.
    function resolved_base_url(self) -> string {
        ai.wire.resolve_credential(self.base_url, null) ?? "https://api.openai.com/v1"
    }

    /// The provider record: everything the shared core needs to know about this
    /// endpoint. Only `stream_options` distinguishes first-party OpenAI from a
    /// bare compatible server.
    /// The provider record: everything the shared chat core needs to know
    /// about this endpoint.
    function compat(self) -> root.internal.ChatCompat {
        root.internal.ChatCompat.new(
            provider = self.provider(),
            base_url = self.resolved_base_url(),
            api_key_env = "OPENAI_API_KEY",
            api_key_required = true,
            send_stream_options = true,
            cache_breakpoints = true,
            default_cache_args = self.default_cache_args(),
            inline_pdf_urls = self.inline_pdf_urls,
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
            max_completion_tokens = self.max_completion_tokens,
            top_p = self.top_p,
            stop = self.stop,
            seed = self.seed,
            headers = self.headers,
            query_params = self.query_params,
            request_body = self.request_body,
            structured_output = self.structured_output,
        )
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "openai-chat"
        }

        /// What a `${cache()}` sends as `prompt_cache_breakpoint` on the part
        /// before it: `{"mode": "explicit"}`. Null for GPT-5.5 and earlier,
        /// which reject the field; a `${cache()}` sends nothing there.
        function default_cache_args(self) -> baml.json.json {
            root.internal.default_cache_breakpoint(self.model)
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal
                .chat_preview(self.compat(), self.params(preview = true), input) catch_all (e) {
                    _ => throw ai.errors.normalize(e),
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
                _ => throw ai.errors.normalize_invoke(e),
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
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
