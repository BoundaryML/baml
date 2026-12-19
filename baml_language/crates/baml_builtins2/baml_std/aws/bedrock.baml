class BedrockClient {
    model: string,

    region: ai.Credential?,
    profile: ai.Credential?,
    access_key_id: ai.Credential?,
    secret_access_key: ai.Credential?,
    session_token: ai.Credential?,
    endpoint_url: ai.Credential?,

    max_tokens: int?,
    temperature: float?,
    top_p: float?,
    stop_sequences: string[]?,

    tool_choice: string?,

    cache_system_prompt: bool,
    cache_tools: bool,

    additional_model_request_fields: baml.json.json?,
    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,
    capture_wire: bool,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    function new(
        model: string,
        region: ai.Credential? = null,
        profile: ai.Credential? = null,
        access_key_id: ai.Credential? = null,
        secret_access_key: ai.Credential? = null,
        session_token: ai.Credential? = null,
        endpoint_url: ai.Credential? = null,
        max_tokens: int? = null,
        temperature: float? = null,
        top_p: float? = null,
        stop_sequences: string[]? = null,
        tool_choice: string? = null,
        cache_system_prompt: bool = false,
        cache_tools: bool = false,
        additional_model_request_fields: baml.json.json? = null,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        capture_wire: bool = true,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
    ) -> BedrockClient {
        BedrockClient {
            model: model,
            region: region,
            profile: profile,
            access_key_id: access_key_id,
            secret_access_key: secret_access_key,
            session_token: session_token,
            endpoint_url: endpoint_url,
            max_tokens: max_tokens,
            temperature: temperature,
            top_p: top_p,
            stop_sequences: stop_sequences,
            tool_choice: tool_choice,
            cache_system_prompt: cache_system_prompt,
            cache_tools: cache_tools,
            additional_model_request_fields: additional_model_request_fields,
            request_body: request_body,
            headers: headers,
            query_params: query_params,
            capture_wire: capture_wire,
            timeout: timeout,
        }
    }

    function resolved_endpoint_url(self) -> string? {
        ai.wire.resolve_credential(self.endpoint_url, null)
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "aws-bedrock"
        }

        function default_cache_args(self) -> baml.json.json {
            if (root.internal._supports_cache_point(self.model)) {
                { "type": "default" }
            } else {
                null
            }
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.build_request(self, input, preview = true) catch_all (e) {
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
