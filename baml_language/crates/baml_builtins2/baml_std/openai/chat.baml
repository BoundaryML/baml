class ChatClient {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,

    temperature: float?,
    max_tokens: int?,
    max_completion_tokens: int?,
    top_p: float?,
    stop: string[]?,
    seed: int?,
    capture_wire: bool,
    structured_output: bool,
    inline_pdf_urls: bool,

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
            timeout: timeout,
            request_body: request_body,
            headers: headers,
            query_params: query_params,
            temperature: temperature,
            max_tokens: max_tokens,
            max_completion_tokens: max_completion_tokens,
            top_p: top_p,
            stop: stop,
            seed: seed,
            capture_wire: capture_wire,
            structured_output: structured_output,
            inline_pdf_urls: inline_pdf_urls,
        }
    }

    function resolved_api_key(self) -> string? {
        ai.wire.resolve_credential(self.api_key, "OPENAI_API_KEY")
    }

    function resolved_base_url(self) -> string {
        ai.wire.resolve_credential(self.base_url, null) ?? "https://api.openai.com/v1"
    }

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
