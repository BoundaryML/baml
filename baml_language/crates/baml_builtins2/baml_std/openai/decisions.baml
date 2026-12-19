class DecisionsClient {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,
    capture_wire: bool,

    function new(
        model: string = "gpt-6-luna",
        api_key: ai.Credential? = env.OPENAI_API_KEY,
        base_url: ai.Credential? = "https://api.openai.com/v1",
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        capture_wire: bool = true,
    ) -> DecisionsClient {
        DecisionsClient {
            model: model,
            api_key: api_key,
            base_url: base_url,
            timeout: timeout,
            capture_wire: capture_wire,
        }
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "openai-decisions"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.decisions
                .request(self, input, root.internal.decisions.plan(input), true) catch_all (e) {
                    _ => throw ai.errors.normalize(e),
                }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.decisions.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
