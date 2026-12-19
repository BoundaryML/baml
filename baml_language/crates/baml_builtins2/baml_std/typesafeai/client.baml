class Client {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,
    capture_wire: bool,
    long_context: bool,
    headers: map<string, string>?,

    function new(
        model: string = "jev-latest",
        api_key: ai.Credential? = env.TYPESAFE_API_KEY,
        base_url: ai.Credential? = "https://api.typesafe.ai/v1",
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        capture_wire: bool = true,
        long_context: bool = false,
        headers: map<string, string>? = null,
    ) -> Client {
        Client {
            model: model,
            api_key: api_key,
            base_url: base_url,
            timeout: timeout,
            capture_wire: capture_wire,
            long_context: long_context,
            headers: headers,
        }
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "typesafeai"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.request(self, input, root.internal.plan(input), true) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
