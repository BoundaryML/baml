class AzureClient {
    model: string,
    resource_name: string?,
    deployment_id: string?,
    api_version: string?,
    base_url: ai.Credential?,

    api_key: ai.Credential?,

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
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    function new(
        model: string,
        resource_name: string? = null,
        deployment_id: string? = null,
        api_version: string? = "2024-10-21",
        base_url: ai.Credential? = null,
        api_key: ai.Credential? = null,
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
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
    ) -> AzureClient {
        AzureClient {
            model: model,
            resource_name: resource_name,
            deployment_id: deployment_id,
            api_version: api_version,
            base_url: base_url,
            api_key: api_key,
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
            timeout: timeout,
        }
    }

    function resolved_api_key(self) -> string? {
        ai.wire.resolve_credential(self.api_key, "AZURE_OPENAI_API_KEY")
    }

    function resolved_base_url(self) -> string {
        if let explicit: string = ai.wire.resolve_credential(self.base_url, null) {
            if (self.resource_name != null || self.deployment_id != null) {
                throw root.internal._azure_reject(
                    "openai.AzureClient takes base_url OR resource_name/deployment_id, not both",
                );
            }
            return explicit;
        }
        let deployment: string = self.deployment_id else {
            throw root.internal._azure_reject(
                "openai.AzureClient needs a deployment: set deployment_id to the deployment's name, or base_url to its full URL",
            );
        };
        if let resource_name: string = self.resource_name {
            return `https://${resource_name}.openai.azure.com/openai/deployments/${deployment}`;
        }
        if let endpoint: string = ai.wire.resolve_credential(null, "AZURE_OPENAI_ENDPOINT") {
            let origin = if (endpoint.ends_with("/")) {
                endpoint.slice(0, endpoint.length() - 1)
            } else {
                endpoint
            };
            return `${origin}/openai/deployments/${deployment}`;
        }
        throw root.internal._azure_reject(
            "openai.AzureClient needs the resource for deployment_id: set resource_name, or the AZURE_OPENAI_ENDPOINT environment variable, or base_url instead of deployment_id",
        );
    }

    function compat(self) -> root.internal.ChatCompat {
        let query: map<string, string> = {};
        if let version: string = self.api_version {
            let _ = query.set("api-version", version);
        }
        root.internal.ChatCompat.new(
            provider = self.provider(),
            base_url = self.resolved_base_url(),
            auth = root.internal.ChatAuth.ApiKeyHeader,
            api_key_env = "AZURE_OPENAI_API_KEY",
            api_key_required = true,
            default_max_tokens = 4096,
            compat_query = query,
            cache_breakpoints = true,
            default_cache_args = self.default_cache_args(),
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
        )
    }

    implements ai.Client {
        function default_cache_args(self) -> baml.json.json {
            root.internal.default_cache_breakpoint(self.model)
        }

        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "azure"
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
