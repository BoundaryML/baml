class ResponsesClient {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    temperature: float?,
    top_p: float?,
    max_output_tokens: int?,
    reasoning_effort: string?,
    reasoning_summary: string?,
    verbosity: string?,
    parallel_tool_calls: bool?,
    store: bool,

    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,
    capture_wire: bool,
    structured_output: bool,

    function new(
        model: string = "gpt-4o-mini",
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        temperature: float? = null,
        top_p: float? = null,
        max_output_tokens: int? = null,
        reasoning_effort: string? = null,
        reasoning_summary: string? = null,
        verbosity: string? = null,
        parallel_tool_calls: bool? = null,
        store: bool = false,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        capture_wire: bool = true,
        structured_output: bool = false,
    ) -> ResponsesClient {
        ResponsesClient {
            model: model,
            api_key: api_key,
            base_url: base_url,
            timeout: timeout,
            temperature: temperature,
            top_p: top_p,
            max_output_tokens: max_output_tokens,
            reasoning_effort: reasoning_effort,
            reasoning_summary: reasoning_summary,
            verbosity: verbosity,
            parallel_tool_calls: parallel_tool_calls,
            store: store,
            request_body: request_body,
            headers: headers,
            query_params: query_params,
            capture_wire: capture_wire,
            structured_output: structured_output,
        }
    }

    function resolved_api_key(self) -> string {
        if let k: string = ai.wire.resolve_credential(self.api_key, "OPENAI_API_KEY") {
            return k;
        }
        throw ai.errors.InvalidRequest {
            provider: "openai",
            status_code: null,
            detail: `openai needs an API key: pass api_key (a literal or env.NAME), or set one of the variables it consulted — ${ai.wire.credential_sources(self.api_key, "OPENAI_API_KEY")}`,
            raw_body: null,
        };
    }

    function resolved_base_url(self) -> string? {
        ai.wire.resolve_credential(self.base_url, null)
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "openai"
        }

        function default_cache_args(self) -> baml.json.json {
            root.internal.default_cache_breakpoint(self.model)
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.preview(self, input) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            root.internal.invoke_stream(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
