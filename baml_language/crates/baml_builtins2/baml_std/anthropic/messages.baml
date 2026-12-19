class ThinkingConfig {
    type: string,
    budget_tokens: int?,

    function enabled(budget_tokens: int) -> ThinkingConfig {
        let budget = budget_tokens;
        ThinkingConfig {
            type: "enabled",
            budget_tokens: budget,
        }
    }

    function disabled() -> ThinkingConfig {
        let kind = "disabled";
        ThinkingConfig {
            type: kind,
            budget_tokens: null,
        }
    }
}

class ToolChoice {
    type: string,
    name: string?,
    disable_parallel_tool_use: bool?,

    function auto(disable_parallel_tool_use: bool? = null) -> ToolChoice {
        let parallel = disable_parallel_tool_use;
        ToolChoice {
            type: "auto",
            name: null,
            disable_parallel_tool_use: parallel,
        }
    }

    function any(disable_parallel_tool_use: bool? = null) -> ToolChoice {
        let parallel = disable_parallel_tool_use;
        ToolChoice {
            type: "any",
            name: null,
            disable_parallel_tool_use: parallel,
        }
    }

    function tool(name: string, disable_parallel_tool_use: bool? = null) -> ToolChoice {
        let chosen = name;
        ToolChoice {
            type: "tool",
            name: chosen,
            disable_parallel_tool_use: disable_parallel_tool_use,
        }
    }

    function none() -> ToolChoice {
        let kind = "none";
        ToolChoice {
            type: kind,
            name: null,
            disable_parallel_tool_use: null,
        }
    }
}

class Client {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    max_tokens: int,
    temperature: float?,
    top_p: float?,
    top_k: int?,
    stop_sequences: string[]?,
    thinking: ThinkingConfig?,
    tool_choice: ToolChoice?,

    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,
    capture_wire: bool,

    function new(
        model: string = "claude-haiku-4-5",
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        max_tokens: int = 8192,
        temperature: float? = null,
        top_p: float? = null,
        top_k: int? = null,
        stop_sequences: string[]? = null,
        thinking: ThinkingConfig? = null,
        tool_choice: ToolChoice? = null,
        request_body: baml.json.json? = null,
        headers: map<string, string>? = null,
        query_params: map<string, string>? = null,
        capture_wire: bool = true,
    ) -> Client {
        Client {
            model: model,
            api_key: api_key,
            base_url: base_url,
            timeout: timeout,
            max_tokens: max_tokens,
            temperature: temperature,
            top_p: top_p,
            top_k: top_k,
            stop_sequences: stop_sequences,
            thinking: thinking,
            tool_choice: tool_choice,
            request_body: request_body,
            headers: headers,
            query_params: query_params,
            capture_wire: capture_wire,
        }
    }

    function resolved_api_key(self) -> string {
        if let k: string = ai.wire.resolve_credential(self.api_key, "ANTHROPIC_API_KEY") {
            return k;
        }
        throw root.internal._reject(
            `anthropic needs an API key: pass api_key (a literal or env.NAME), or set one of the variables it consulted — ${ai.wire.credential_sources(self.api_key, "ANTHROPIC_API_KEY")}`,
        );
    }

    function resolved_base_url(self) -> string? {
        ai.wire.resolve_credential(self.base_url, null)
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "anthropic"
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

        function default_cache_args(self) -> baml.json.json {
            root.internal.default_cache_control()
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
