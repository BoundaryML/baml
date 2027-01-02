/// TypeSafe's JEV classifier (POST {base_url}/systemone).
/// Bool and float outputs use Noul; enums and finite unions use Choice.
/// Classes are flattened into one question per leaf. Unsupported output
/// types, empty instructions, tools, and media are rejected before HTTP.
/// JEV does not stream. Use invoke or an ordinary LLM function call.
class Client {
    model: string,
    api_key: ai.Credential?,
    base_url: ai.Credential?,
    // The deadlines of one request attempt: a Duration is the end-to-end
    // total; ai.LlmTimeoutOptions also sets the connect limit. This client
    // does not stream, so first_token_timeout and stream_token_timeout are
    // ignored. Null is the default: 5 minutes total, 10 seconds to connect.
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,
    capture_wire: bool,
    // Sends `TypeSafe-Danger-Zone-Long-Context: true`, which raises JEV's
    // context limits from 64k per request / 32k per question to 262k.
    long_context: bool,
    // Extra request headers, applied last so they override every default,
    // including the long-context header and the api_key `authorization`.
    // Names are lower-cased.
    headers: map<string, string>?,

    /// Construction is pure. Credentials resolve when invoking, using
    /// TYPESAFE_API_KEY unless an explicit credential is provided.
    function new(
        model: string = "jev-latest",
        own api_key: ai.Credential? = env.TYPESAFE_API_KEY,
        own base_url: ai.Credential? = "https://api.typesafe.ai/v1",
        own timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
        capture_wire: bool = true,
        long_context: bool = false,
        own headers: map<string, string>? = null,
    ) -> Client {
        Client {
            model: model,
            api_key: own api_key,
            base_url: own base_url,
            timeout: own timeout,
            capture_wire: capture_wire,
            long_context: long_context,
            headers: own headers,
        }
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "typesafeai"
        }

        /// Preview the request without resolving credentials or performing IO.
        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.request(self, input, root.internal.plan(input), true) catch_all (e) {
                _ => throw ai.errors.normalize(own e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(own e),
            }
        }
    }
}
