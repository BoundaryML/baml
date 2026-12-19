class VertexClient {
    model: string,
    project_id: ai.Credential?,
    location: string?,
    credentials_json: ai.Credential?,
    credentials_file: ai.Credential?,
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,

    temperature: float?,
    max_output_tokens: int?,
    top_p: float?,
    top_k: int?,
    stop_sequences: string[]?,
    response_modalities: string[]?,

    safety_settings: SafetySetting[]?,

    capture_wire: bool,

    function new(
        model: string = "gemini-2.5-flash",
        project_id: ai.Credential? = null,
        location: string? = null,
        credentials_json: ai.Credential? = null,
        credentials_file: ai.Credential? = null,
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        temperature: float? = null,
        max_output_tokens: int? = null,
        top_p: float? = null,
        top_k: int? = null,
        stop_sequences: string[]? = null,
        response_modalities: string[]? = null,
        safety_settings: SafetySetting[]? = null,
        capture_wire: bool = true,
    ) -> VertexClient {
        VertexClient {
            model: model,
            project_id: project_id,
            location: location,
            credentials_json: credentials_json,
            credentials_file: credentials_file,
            api_key: api_key,
            base_url: base_url,
            timeout: timeout,
            request_body: request_body,
            headers: headers,
            query_params: query_params,
            temperature: temperature,
            max_output_tokens: max_output_tokens,
            top_p: top_p,
            top_k: top_k,
            stop_sequences: stop_sequences,
            response_modalities: response_modalities,
            safety_settings: safety_settings,
            capture_wire: capture_wire,
        }
    }

    function resolved_api_key(self) -> string? {
        ai.wire.resolve_credential(self.api_key, null)
    }

    function resolved_base_url(self) -> string? {
        ai.wire.resolve_credential(self.base_url, null)
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "vertex"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.vertex_preview(self, input) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.vertex_invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }

        function default_cache_args(self) -> baml.json.json {
            if (root.internal._vertex_publisher(self) == "anthropic") {
                anthropic.internal.default_cache_control()
            } else {
                null
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            root.internal.vertex_invoke_stream(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
