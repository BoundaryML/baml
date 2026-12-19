class AiGatewayImageClient {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,

    n: int?,
    size: string?,
    aspect_ratio: string?,
    seed: int?,

    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,
    capture_wire: bool,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    function new(
        model: string = "openai/gpt-image-1",
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
        n: int? = null,
        size: string? = null,
        aspect_ratio: string? = null,
        seed: int? = null,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        capture_wire: bool = true,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
    ) -> AiGatewayImageClient {
        AiGatewayImageClient {
            model: model,
            api_key: api_key,
            base_url: base_url,
            n: n,
            size: size,
            aspect_ratio: aspect_ratio,
            seed: seed,
            request_body: request_body,
            headers: headers,
            query_params: query_params,
            capture_wire: capture_wire,
            timeout: timeout,
        }
    }

    function resolved_api_key(self) -> string {
        if let key: string = ai.wire.resolve_credential(self.api_key, "AI_GATEWAY_API_KEY") {
            return key;
        }
        throw ai.errors.InvalidRequest {
            provider: "ai-gateway-images",
            status_code: null,
            detail: `no AI Gateway API key: set the client's api_key (a literal or env.NAME), or export one of the variables it consulted — ${ai.wire.credential_sources(self.api_key, "AI_GATEWAY_API_KEY")}`,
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
            "ai-gateway-images"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.gateway_images_render(self, input, preview = true) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.gateway_images_invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }

}
