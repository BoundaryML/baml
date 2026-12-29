/// Any OpenAI-compatible chat-completions endpoint:
/// vLLM, LM Studio, TGI, llama.cpp, Together, Fireworks, a corporate gateway.
///
/// Two things separate it from `openai.ChatClient`:
///   * `base_url` is REQUIRED. An unset base URL is a configuration error, not a
///     silent fallback to api.openai.com — sending a private prompt to OpenAI
///     because a variable was unset is the worse failure.
///   * all-text messages are sent as `content: "…"` rather than
///     `content: [{"type":"text",…}]`. Many compatible servers reject the array
///     form outright; media-bearing messages still use parts.
/// It also sends no `stream_options` (undocumented outside first-party OpenAI)
/// and requires no credential — a local server usually has none.
class GenericClient {
    model: string,
    // Required: the endpoint's base, up to and including any version prefix,
    // e.g. "http://localhost:8000/v1". May be a literal or an `env.NAME` ref
    // read at request time. An `env.NAME` whose variable is unset is the same
    // configuration error as no base_url at all.
    base_url: ai.Credential?,
    api_key: ai.Credential?,
    // The deadlines of one request attempt: a Duration is the end-to-end
    // total; ai.LlmTimeoutOptions also sets the connect, first-token and
    // stream-token limits. Null is the default: 5 minutes total, 10 seconds
    // to connect. Browser/Wasm does not enforce the transport limits.
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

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
    /// - `inline_pdf_urls`: fetch a PDF URL and send it inline (true), or
    ///   send the URL itself (false; see the field of the same name).
    function new(
        model: string,
        base_url: ai.Credential? = null,
        api_key: ai.Credential? = null,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        temperature: float? = null,
        max_tokens: int? = null,
        top_p: float? = null,
        stop: string[]? = null,
        seed: int? = null,
        capture_wire: bool = true,
        inline_pdf_urls: bool = true,
    ) -> GenericClient {
        GenericClient {
            model: model,
            base_url: base_url,
            api_key: api_key,
            timeout: timeout.clone(),
            request_body: request_body.clone(),
            headers: headers.clone(),
            query_params: query_params.clone(),
            temperature: temperature,
            max_tokens: max_tokens,
            top_p: top_p,
            stop: stop.clone(),
            seed: seed,
            capture_wire: capture_wire,
            inline_pdf_urls: inline_pdf_urls,
        }
    }

    /// No canonical variable: an unauthenticated request is the normal case for
    /// a self-hosted server, so a missing key is not an error here.
    function resolved_api_key(self) -> string? {
        ai.wire.resolve_credential(self.api_key, null)
    }

    /// Throws `ai.errors.InvalidRequest` when no base_url resolves. A
    /// `base_url = env.NAME` naming an UNSET variable resolves to null and lands
    /// here too, so it reports the same clear configuration error rather than a
    /// mystery request to nowhere.
    function resolved_base_url(self) -> string {
        if let explicit: string = ai.wire.resolve_credential(self.base_url, null) {
            return explicit;
        }
        // A `base_url = env.NAME` whose variable is not set must not degrade
        // into a mystery request, so it raises the same error a plainly-unset
        // base_url does — plus the names it consulted, so the ref's own
        // variable is reported.
        throw root.internal._reject(
            "openai-generic",
            `openai.GenericClient requires base_url (a literal or env.NAME naming a set variable): the endpoint of the OpenAI-compatible server, e.g. "http://localhost:8000/v1". Checked: ${ai.wire.credential_sources(self.base_url, null)}`,
        );
    }

    /// The provider record: everything the shared chat core needs to know
    /// about this endpoint.
    function compat(self) -> root.internal.ChatCompat {
        root.internal.ChatCompat.new(
            provider = self.provider(),
            base_url = self.resolved_base_url(),
            collapse_text_content = true,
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
            top_p = self.top_p,
            stop = self.stop,
            seed = self.seed,
            headers = self.headers,
            query_params = self.query_params,
            request_body = self.request_body,
        )
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "openai-generic"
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
