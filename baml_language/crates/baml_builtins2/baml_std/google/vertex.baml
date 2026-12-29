/// Gemini on Vertex AI: the same models as `google.GeminiClient`, reached
/// through a Google Cloud project with Google Cloud credentials.
///
/// Three ways to authenticate, in the order the client tries them:
///
///   * `credentials_json` — an inline credential document (service account,
///     authorized user, workload identity federation, impersonated service
///     account);
///   * `credentials_file` — a path to one, plus the
///     `GOOGLE_APPLICATION_CREDENTIALS_CONTENT` env var holding a document
///     inline;
///   * nothing — Application Default Credentials
///     (`GOOGLE_APPLICATION_CREDENTIALS`, the well-known ADC file, the gcloud
///     config file, the GCE metadata server).
///
/// `credentials_json` and `credentials_file` are `ai.Credential`s: a literal,
/// or `env.NAME`, read when a request is built. A variable that is unset, or
/// any blank value, counts as not configured, and the next way is tried.
/// `GOOGLE_APPLICATION_CREDENTIALS` is always a file path, as in google-auth;
/// a document goes in `credentials_json` (or
/// `GOOGLE_APPLICATION_CREDENTIALS_CONTENT`).
///
/// A v0 `credentials` option ports by what it held: a path becomes
/// `credentials_file` and a document becomes `credentials_json` (v0 told the
/// two apart; v1 does not). v0's `credentials_content` is `credentials_json`.
/// A document kept in `GOOGLE_APPLICATION_CREDENTIALS` moves to a variable of
/// its own, read with `credentials_json = env.NAME`, or to
/// `GOOGLE_APPLICATION_CREDENTIALS_CONTENT`: other Google libraries in the same
/// process read `GOOGLE_APPLICATION_CREDENTIALS` as a path.
///
/// `api_key` selects Vertex AI **express mode** instead: the key rides the URL
/// as `?key=…`, no credentials are read, and the request goes to the
/// project-less global endpoint unless a project is configured.
class VertexClient {
    model: string,
    // null resolves from GOOGLE_CLOUD_PROJECT / the credential document at
    // request time; construction never touches env or the filesystem.
    project_id: ai.Credential?,
    // null resolves from GOOGLE_CLOUD_LOCATION / GOOGLE_CLOUD_REGION, else
    // the multi-region `global` endpoint.
    location: string?,
    // An inline credential document, or the path to one. A value that is set
    // is used as-is: a broken one raises instead of falling back. An unset
    // `env.NAME` or a blank value is not set.
    credentials_json: ai.Credential?,
    credentials_file: ai.Credential?,
    // Express-mode API key (opt-in; there is deliberately no ambient env
    // fallback, so an unrelated GOOGLE_API_KEY cannot downgrade a
    // project-scoped client).
    // A literal string or `env.NAME` (a late-bound `baml.env.Ref` read at
    // request time); null keeps OAuth2 credentials as the path.
    api_key: ai.Credential?,
    // Replaces the whole `…/publishers/google/models` prefix; the caller owns
    // the path from there on.
    base_url: ai.Credential?,
    // The deadlines of one request attempt: a Duration is the end-to-end
    // total; ai.LlmTimeoutOptions also sets the connect, first-token and
    // stream-token limits. Null is the default: 5 minutes total, 10 seconds
    // to connect. Browser/Wasm does not enforce the transport limits.
    timeout: baml.time.Duration | ai.LlmTimeoutOptions | null,

    // ── passthrough (PLAN P0.3) ──────────────────────────────────────────
    request_body: baml.json.json?,
    headers: map<string, string>?,
    query_params: map<string, string>?,

    // ── typed generationConfig ───────────────────────────────────────────
    temperature: float?,
    max_output_tokens: int?,
    top_p: float?,
    top_k: int?,
    stop_sequences: string[]?,
    response_modalities: string[]?,

    safety_settings: SafetySetting[]?,

    // Record request/response bodies (and raw SSE events) on the ModelCall wire
    // records delivered through on_event. Status, headers, and timing are
    // always recorded; this flag only gates the bodies.
    capture_wire: bool,

    /// Creates a client. Construction reads no environment variable, so
    /// declaring one is always safe; credentials and endpoints resolve when a
    /// request is built.
    function new(
        model: string = "gemini-2.5-flash",
        project_id: ai.Credential? = null,
        location: string? = null,
        credentials_json: ai.Credential? = null,
        credentials_file: ai.Credential? = null,
        api_key: ai.Credential? = null,
        base_url: ai.Credential? = null,
        timeout: baml.time.Duration | ai.LlmTimeoutOptions | null = null,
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
    ) -> VertexClient {
        VertexClient {
            model: model,
            project_id: project_id,
            location: location,
            credentials_json: credentials_json,
            credentials_file: credentials_file,
            api_key: api_key,
            base_url: base_url,
            timeout: timeout.clone(),
            request_body: request_body.clone(),
            headers: headers.clone(),
            query_params: query_params.clone(),
            temperature: temperature,
            max_output_tokens: max_output_tokens,
            top_p: top_p,
            top_k: top_k,
            stop_sequences: stop_sequences.clone(),
            response_modalities: response_modalities.clone(),
            safety_settings: safety_settings.clone(),
            capture_wire: capture_wire,
        }
    }

    /// The express-mode key, or null for OAuth2. Unlike the other providers
    /// this may legitimately be absent: credentials are the normal path.
    function resolved_api_key(self) -> string? {
        ai.wire.resolve_credential(self.api_key, null)
    }

    /// The request-time base URL, or null to build one from project + location.
    function resolved_base_url(self) -> string? {
        ai.wire.resolve_credential(self.base_url, null)
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "vertex"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            root.internal.vertex_preview(self, input) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.vertex_invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }

        /// What a `${cache()}` sends. A Claude model is served over the
        /// Anthropic Messages wire and takes its `cache_control`; Gemini has
        /// no cache marker, so a `${cache()}` sends nothing there.
        function default_cache_args(self) -> baml.json.json {
            if (root.internal._vertex_publisher(self) == "anthropic") {
                anthropic.internal.default_cache_control()
            } else {
                null
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            root.internal.vertex_invoke_stream(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}
