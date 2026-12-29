/// One model turn against the Amazon Bedrock Converse
/// API (`POST /model/{modelId}/converse`).
///
/// The wire format, the URL and the response parse are pure BAML
/// (`aws.internal`, internal/bedrock.baml); only the SigV4 signature is
/// Rust, because the stdlib has no HMAC-SHA256 (`aws.internal.sign_request`,
/// internal/auth.baml).
///
/// Credentials and region are NEVER read at construction time. `new()` is pure,
/// so declaring a client is always safe; the AWS provider chain (environment,
/// shared config/credentials files, `credential_process`, SSO cache, container
/// endpoint, EC2 IMDS) runs when a request is signed.
///
/// Every credential and endpoint option is a literal or `env.NAME`, read when
/// a request is built. A variable that is unset, or any blank value, counts as
/// not set. Prefer `env.NAME` for the secret options, so the client value never
/// holds them.
class BedrockClient {
    /// A foundation-model id (`anthropic.claude-3-5-haiku-20241022-v1:0`), a
    /// cross-region inference-profile id (`us.anthropic.claude-haiku-4-5-…`),
    /// or a full model/inference-profile ARN. It is a URL path label, not a
    /// body field: `/` and `:` are percent-encoded so an ARN stays one path
    /// segment. There is no default — model availability is per-account and
    /// per-region, so there is no id that is right everywhere.
    model: string,

    // --- credentials and endpoint ------------------------------------------
    /// Explicit region. `null` resolves `AWS_REGION`, then
    /// `AWS_DEFAULT_REGION`, then the active profile's `region`; if none of
    /// those produce one, the request fails with a message naming all of them
    /// (unless `endpoint_url` is set, which needs no region for the URL —
    /// signing still scopes to the resolved region).
    region: ai.Credential?,
    /// Named profile in the shared config/credentials files. `null` uses
    /// `AWS_PROFILE`, else `default`.
    profile: ai.Credential?,
    /// Explicit static credentials, which replace the provider chain. They are
    /// all-or-nothing: when any of `access_key_id`, `secret_access_key` and
    /// `session_token` reads a value, the key pair must both read one, or the
    /// request fails naming what is missing rather than signing as another
    /// identity. When none reads a value (`env.NAME` options whose variables
    /// are all unset, as on a host with an instance role), the provider chain
    /// runs.
    access_key_id: ai.Credential?,
    secret_access_key: ai.Credential?,
    /// Session token for temporary (STS/SSO) credentials. Long-lived keys
    /// have none, so one that reads nothing is left out.
    session_token: ai.Credential?,
    /// Replaces `https://bedrock-runtime.<region>.amazonaws.com` — a VPC
    /// endpoint, a LocalStack instance, or a test server. A trailing slash is
    /// tolerated. Setting it bypasses region resolution for the URL.
    ///
    /// A literal string, or `env.NAME` (a late-bound `baml.env.Ref` read at
    /// request time) so a `const Name = ...` binding — evaluated during
    /// `$init`, which cannot run io sysops — stays pure while a deployment
    /// still points the client somewhere else.
    endpoint_url: ai.Credential?,

    // --- inference parameters (Converse `inferenceConfig`) ------------------
    /// Maximum tokens to generate. Wire type is a 32-bit int.
    max_tokens: int?,
    temperature: float?,
    top_p: float?,
    stop_sequences: string[]?,

    // --- tools --------------------------------------------------------------
    /// `toolConfig.toolChoice`: `"auto"`, `"any"` (alias `"required"`), or a
    /// tool name to force. `null` omits the field, which is the API default
    /// and the only shape every Bedrock model family accepts.
    ///
    /// NOTE on replayed tool results: `toolResult.status` ("success"/"error")
    /// is only supported by Amazon Nova and Anthropic Claude 3/4, so it is sent
    /// only when `model` names one of those families. Other families still get
    /// the result text, which carries the tool's error message.
    tool_choice: string?,

    // --- prompt caching -----------------------------------------------------
    /// Append a `cachePoint` after the system content, making the system
    /// prompt reusable across calls. A checkpoint anywhere else is written in
    /// the prompt, as `${cache()}`.
    cache_system_prompt: bool,
    /// Append a `cachePoint` after the tool list, making the tool definitions
    /// reusable across calls.
    cache_tools: bool,

    // --- passthrough (PLAN P0.3) --------------------------------------------
    /// `additionalModelRequestFields`: model-specific parameters Converse has
    /// no first-class field for, e.g. `{"top_k": 50}` or
    /// `{"reasoning_config": {"type": "enabled", "budget_tokens": 1024}}`.
    /// This is the engine's `additional_model_request_fields` option.
    additional_model_request_fields: baml.json.json?,
    /// Deep-merged into the serialized request as the last step before it is
    /// signed: maps merge recursively, a `null` value deletes that key, and
    /// everything else replaces. Use it to reach any Converse field the typed
    /// request does not model (`guardrailConfig`, `promptVariables`, …).
    request_body: baml.json.json?,
    /// Extra request headers, applied BEFORE signing so they are covered by
    /// the signature. Names are lowercased; a name the client already sets is
    /// replaced, not duplicated.
    headers: map<string, string>?,
    /// Extra query parameters, appended (and percent-encoded) BEFORE signing.
    query_params: map<string, string>?,
    /// Record request/response bodies on the ModelCall wire records delivered
    /// through on_event. Status, headers, and timing are always recorded; this
    /// flag only gates the bodies.
    capture_wire: bool,
    // The deadlines of one request attempt: a Duration is the end-to-end
    // total; ai.LlmTimeoutOptions also sets the connect, first-token and
    // stream-token limits. Null is the default: 5 minutes total, 10 seconds
    // to connect. Browser/Wasm does not enforce the transport limits.
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    /// Creates a client. Construction reads no environment variable, so
    /// declaring one is always safe; credentials and endpoints resolve when a
    /// request is built.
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
            stop_sequences: stop_sequences.clone(),
            tool_choice: tool_choice,
            cache_system_prompt: cache_system_prompt,
            cache_tools: cache_tools,
            additional_model_request_fields: additional_model_request_fields.clone(),
            request_body: request_body.clone(),
            headers: headers.clone(),
            query_params: query_params.clone(),
            capture_wire: capture_wire,
            timeout: timeout.clone(),
        }
    }

    /// The request-time endpoint override: the explicit value (a literal, or
    /// the value of the variable an `env.NAME` ref points at), else null
    /// (build the regional host). Bedrock has no canonical endpoint variable.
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

        /// What a `${cache()}` sends as a `cachePoint` block: a checkpoint
        /// with the default 5-minute lifetime, for a Claude or Nova model.
        /// Null for every other model, where Converse rejects a checkpoint;
        /// a `${cache()}` sends nothing there.
        function default_cache_args(self) -> baml.json.json {
            if (root.internal._supports_cache_point(self.model)) {
                { "type": "default" }
            } else {
                null
            }
        }

        /// This is deliberately the unsigned Converse request. Signing is an
        /// invocation concern and would read credentials during a snapshot.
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

    /// ConverseStream. Its binary `application/vnd.amazon.eventstream`
    /// response is decoded natively by `baml.http.send_sse`.
    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            root.internal.invoke_stream(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
