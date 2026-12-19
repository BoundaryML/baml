class ImageClient {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,

    n: int?,
    size: string?,
    quality: string?,
    background: string?,
    output_format: string?,
    output_compression: int?,
    moderation: string?,
    style: string?,
    user: string?,
    response_format: string?,

    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,
    capture_wire: bool,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    function new(
        model: string = "gpt-image-2.6-sunburst",
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
        n: int? = null,
        size: string? = null,
        quality: string? = null,
        background: string? = null,
        output_format: string? = null,
        output_compression: int? = null,
        moderation: string? = null,
        style: string? = null,
        user: string? = null,
        response_format: string? = null,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        capture_wire: bool = true,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
    ) -> ImageClient {
        ImageClient {
            model: model,
            api_key: api_key,
            base_url: base_url,
            n: n,
            size: size,
            quality: quality,
            background: background,
            output_format: output_format,
            output_compression: output_compression,
            moderation: moderation,
            style: style,
            user: user,
            response_format: response_format,
            request_body: request_body,
            headers: headers,
            query_params: query_params,
            capture_wire: capture_wire,
            timeout: timeout,
        }
    }

    function resolved_api_key(self) -> string {
        if let key: string = ai.wire.resolve_credential(self.api_key, "OPENAI_API_KEY") {
            return key;
        }
        throw ai.errors.InvalidRequest {
            provider: "openai-images",
            status_code: null,
            detail: `no OpenAI API key: set the client's api_key (a literal or env.NAME), or export one of the variables it consulted — ${ai.wire.credential_sources(self.api_key, "OPENAI_API_KEY")}`,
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
            "openai-images"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.images_render(self, input, preview = true) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.images_invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }

}
