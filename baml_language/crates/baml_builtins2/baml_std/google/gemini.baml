class SafetySetting {
    category: string,
    threshold: string,

    function new(category: string, threshold: string) -> SafetySetting {
        SafetySetting {
            category: category,
            threshold: threshold,
        }
    }
}

class GeminiClient {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,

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
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    function new(
        model: string = "gemini-2.5-flash",
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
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
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
    ) -> GeminiClient {
        GeminiClient {
            model: model,
            api_key: api_key,
            base_url: base_url,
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
            timeout: timeout,
        }
    }

    function resolved_api_key(self) -> string {
        if let k: string = ai.wire.resolve_credential(self.api_key, "GOOGLE_API_KEY") {
            return k;
        }
        throw ai.errors.InvalidRequest {
            provider: "google",
            status_code: null,
            detail: `google needs an API key: pass api_key (a literal or env.NAME), or set one of the variables it consulted — ${ai.wire.credential_sources(self.api_key, "GOOGLE_API_KEY")}`,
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
            "google"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.preview(self, input) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.gemini_invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            root.internal.gemini_invoke_stream(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
