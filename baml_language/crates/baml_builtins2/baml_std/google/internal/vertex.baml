function _vertex_scope() -> string {
    "https://www.googleapis.com/auth/cloud-platform"
}

/// (internal) The credential document a request authenticates with (null for
/// Application Default Credentials), and a note naming the `env.NAME` options
/// skipped on the way to it (see `ai.wire.unset_credentials_note`), for the
/// error when it cannot be used.
type VertexCredentials = (string?, string);

/// (internal) The credential to authenticate with, in the client's order:
/// `credentials_json`, the file `credentials_file` names, the
/// `GOOGLE_APPLICATION_CREDENTIALS_CONTENT` env var, else Application Default
/// Credentials (a null `document`).
///
/// A configured source is used AS-IS: a broken value raises rather than
/// silently cascading to the next one. A source whose `env.NAME` is unset or
/// blank is not configured (see `ai.wire.resolve_credential`).
function _vertex_credentials(c: root.VertexClient) -> VertexCredentials {
    if own document: string = ai.wire.resolve_credential(c.credentials_json, null) {
        return (document, "");
    }
    own past_json = ai.wire.unset_credentials_note({
        "credentials_json": c.credentials_json.clone(),
    });
    if own path: string = ai.wire.resolve_credential(c.credentials_file, null) {
        own contents = baml.fs.read(path) catch_all (e) {
            _ => {
                own read_error = match (e) {
                    borrow io: baml.errors.Io => io.message,
                    borrow parse: baml.errors.ParseError => parse.message,
                };
                throw ai.errors.InvalidRequest {
                    provider: "vertex",
                    status_code: null,
                    detail: `${ai.internal._describe_unreadable_credential_file("Vertex AI credentials_file", path, read_error, "credentials_json")}${past_json}`,
                    raw_body: null,
                };
            },
        };
        return (contents, past_json);
    }
    own skipped = ai.wire.unset_credentials_note({
        "credentials_json": c.credentials_json.clone(),
        "credentials_file": c.credentials_file.clone(),
    });
    if own from_env: string = baml.env.get("GOOGLE_APPLICATION_CREDENTIALS_CONTENT") {
        if (from_env.trim() != "") {
            return (from_env, skipped);
        }
    }
    (null, skipped)
}

function _vertex_auth_failure(
    error: baml.errors.Io | baml.errors.AccessError,
    skipped: string,
) -> ai.errors.InvalidRequest {
    own message = match (error) {
        borrow io: baml.errors.Io => io.message,
        borrow access: baml.errors.AccessError => access.message,
    };
    ai.errors.InvalidRequest {
        provider: "vertex",
        status_code: null,
        detail: `Vertex AI authentication failed: ${message}${skipped}`,
        raw_body: null,
    }
}

/// (internal) Express mode: a Vertex API key, which replaces the whole OAuth2 flow with a
/// `key` query parameter. Opt-in only — an ambient GOOGLE_API_KEY must never
/// silently downgrade a project-scoped client.
function _vertex_express_key(c: root.VertexClient) -> string? {
    c.resolved_api_key()
}

function _vertex_key_in_query(c: root.VertexClient) -> bool {
    c.query_params?.get("key") != null
}

/// (internal) Preview only needs to know that a key was configured. Inspecting the
/// Credential union avoids reading an env.Ref whose value may be absent or
/// secret; the live request still resolves it normally.
function _vertex_has_configured_express_key(c: root.VertexClient) -> bool {
    match (c.api_key) {
        borrow literal: string => true,
        borrow named: baml.env.Ref => true,
        null => false,
    }
}

function _vertex_is_express(c: root.VertexClient, preview: bool = false) -> bool {
    if (preview) {
        _vertex_has_configured_express_key(c) || _vertex_key_in_query(c)
    } else {
        _vertex_express_key(c) != null || _vertex_key_in_query(c)
    }
}

/// The region the request is routed to: the explicit option, else
/// `GOOGLE_CLOUD_LOCATION` / `GOOGLE_CLOUD_REGION`, else the multi-region
/// `global` endpoint (google-genai's default for the Vertex backend).
///
/// An explicitly-set empty string is honored, producing a deliberately broken
/// URL, so a misconfigured deployment surfaces instead of silently reaching a
/// different region.
function vertex_location(c: root.VertexClient) -> string {
    if own explicit: string = c.location {
        return explicit;
    }
    if own from_env: string = baml.env.get("GOOGLE_CLOUD_LOCATION") {
        if (from_env.trim() != "") {
            return from_env.trim();
        }
    }
    if own from_region: string = baml.env.get("GOOGLE_CLOUD_REGION") {
        if (from_region.trim() != "") {
            return from_region.trim();
        }
    }
    "global"
}

/// The project the request is billed to: the explicit option, else
/// `GOOGLE_CLOUD_PROJECT` / `GCLOUD_PROJECT`, else whatever the credential
/// document and the google-auth chain report. Null means "not discoverable".
///
/// Express mode never consults credentials — a keyed request has none, and the
/// ADC chain would otherwise reach for the GCE metadata server.
/// Express mode is decided BEFORE the environment is consulted: an express key
/// is issued for the project-less express endpoint, and an ambient
/// `GOOGLE_CLOUD_PROJECT` (which every Cloud Run / GCE runtime sets by itself)
/// is not a configuration of THIS client — letting it through would silently
/// re-point a keyed client at a project-scoped URL the key cannot authorize.
/// An explicit `project_id` option still wins, since that IS configuration.
function vertex_project_id(c: root.VertexClient, preview: bool = false) -> string? {
    own explicit = ai.wire.resolve_credential(c.project_id, null);
    if own configured: string = explicit {
        return configured;
    }
    if (_vertex_is_express(c, preview = preview)) {
        return null;
    }
    if own from_env: string = baml.env.get("GOOGLE_CLOUD_PROJECT") {
        if (from_env.trim() != "") {
            return from_env.trim();
        }
    }
    if own legacy: string = baml.env.get("GCLOUD_PROJECT") {
        if (legacy.trim() != "") {
            return legacy.trim();
        }
    }
    if (preview) {
        "preview-project"
    } else {
        own (document, skipped) = _vertex_credentials(c);
        root.internal.gcp_project_id(document) catch_all (e) {
            _ => throw _vertex_auth_failure(e, skipped),
        }
    }
}

function _vertex_publisher(c: root.VertexClient) -> string {
    if (c.model.starts_with("claude")) {
        "anthropic"
    } else {
        "google"
    }
}

/// (internal) The multi-region (data-residency) endpoints. `us` and `eu` are not regions
/// in the `{region}-aiplatform.googleapis.com` sense: they are served by
/// `aiplatform.{us|eu}.rep.googleapis.com`.
function _vertex_is_multi_region(location: string) -> bool {
    location == "us" || location == "eu"
}

function _vertex_models_base(c: root.VertexClient, preview: bool = false) -> string {
    if own explicit: string = c.resolved_base_url() {
        return explicit;
    }
    own publisher = _vertex_publisher(c);
    own location = vertex_location(c);
    own host = if (location == "global") {
        "aiplatform.googleapis.com"
    } else if (_vertex_is_multi_region(location)) {
        `aiplatform.${location}.rep.googleapis.com`
    } else {
        `${location}-aiplatform.googleapis.com`
    };
    own project = vertex_project_id(c, preview = preview);
    if own resolved: string = project {
        `https://${host}/v1/projects/${resolved}/locations/${location}/publishers/${publisher}/models`
    } else if (_vertex_is_express(c, preview = preview)) {
        `https://aiplatform.googleapis.com/v1/publishers/${publisher}/models`
    } else {
        throw ai.errors.InvalidRequest {
            provider: "vertex",
            status_code: null,
            detail: `Could not resolve project_id for Vertex AI. Set the client's project_id option, the GOOGLE_CLOUD_PROJECT env var, or supply credentials that carry a project_id.${ai.wire.unset_credentials_note({
                "project_id": c.project_id.clone(),
                "credentials_json": c.credentials_json.clone(),
                "credentials_file": c.credentials_file.clone(),
            })}`,
            raw_body: null,
        };
    }
}

function _vertex_method(c: root.VertexClient, stream: bool) -> string {
    if (_vertex_publisher(c) == "anthropic") {
        if (stream) {
            ":streamRawPredict"
        } else {
            ":rawPredict"
        }
    } else {
        root.internal.gemini_method(stream)
    }
}

function vertex_url(c: root.VertexClient, stream: bool, preview: bool = false) -> string {
    own with_params = root.internal._gm_apply_query(
        `${_vertex_models_base(c, preview = preview)}/${c.model}${_vertex_method(c, stream)}`,
        c.query_params,
    );
    if (preview && _vertex_has_configured_express_key(c)) {
        own params: map<string, string> = { "key": "<PREVIEW>" };
        root.internal._gm_apply_query(with_params, params)
    } else if own key: string = _vertex_express_key(c) {
        own params: map<string, string> = { "key": key };
        root.internal._gm_apply_query(with_params, params)
    } else {
        with_params
    }
}

/// (internal) Claude on Vertex is served by `publishers/anthropic` through `:rawPredict`,
/// whose body is the Anthropic Messages format rather than generateContent.
/// The body is built by the anthropic package's lowering (kept factored from
/// URL/auth for exactly this reuse); Vertex additionally requires
/// `anthropic_version` in the body and does NOT take `model` there — the model
/// is named by the endpoint URL. `{"model": null}` is the deletion spelling of
/// `merge_request_body`, applied over the Anthropic body the shared lowering
/// built; a caller who needs it back can put it in `request_body`, which merges
/// after these fields.
function _vertex_anthropic_body(
    c: root.VertexClient,
    input: ai.ModelTurnInput,
    stream: bool,
    preview: bool = false,
) -> string {
    own vertex_fields: baml.json.json = { "anthropic_version": "vertex-2023-10-16", "model": null };
    own params = anthropic.internal.BodyParams {
        model: c.model,
        max_tokens: c.max_output_tokens ?? 8192,
        temperature: c.temperature,
        top_p: c.top_p,
        top_k: c.top_k,
        stop_sequences: c.stop_sequences.clone(),
        thinking: null,
        tool_choice: null,
        request_body: ai.wire.merge_request_body(vertex_fields, c.request_body),
        provider: "vertex",
        default_cache_args: c.default_cache_args(),
    };
    anthropic.internal.messages_body(params, input, stream, preview = preview)
}

function vertex_render(c: root.VertexClient, input: ai.ModelTurnInput) -> baml.http.Request {
    _vertex_request(c, input, false, preview = false)
}

/// The request one Vertex `render` would send. Preview skips ADC, credential
/// file, and metadata-server access and uses a deterministic bearer marker.
function vertex_preview(c: root.VertexClient, input: ai.ModelTurnInput) -> baml.http.Request {
    _vertex_request(c, input, false, preview = true)
}

function _vertex_request(
    c: root.VertexClient,
    input: ai.ModelTurnInput,
    stream: bool,
    preview: bool = false,
) -> baml.http.Request {
    own body = if (_vertex_publisher(c) == "anthropic") {
        _vertex_anthropic_body(c, input, stream, preview = preview)
    } else {
        root.internal.gemini_build_body(
            input,
            "vertex",
            c.model,
            root.internal._gm_generation_config(
                c.temperature,
                c.max_output_tokens,
                c.top_p,
                c.top_k,
                c.stop_sequences,
                c.response_modalities,
            ),
            c.safety_settings,
            c.request_body,
            fetch_url = false,
            preview = preview,
        )
    };
    own url = vertex_url(c, stream, preview = preview);
    own headers: map<string, string> = { "content-type": "application/json" };
    own with_user = root.internal._gm_apply_headers(own headers, c.headers);
    if (_vertex_is_express(c, preview = preview)) {
        null
    } else {
        if (preview) {
            if (with_user.get("authorization") == null) {
                own _ = with_user.set("authorization", "Bearer <PREVIEW>");
            }
        } else {
            own (document, skipped) = _vertex_credentials(c);
            own token = root.internal.gcp_access_token(document, _vertex_scope()) catch_all (e) {
                _ => throw _vertex_auth_failure(e, skipped),
            };
            own _ = with_user.set("authorization", `Bearer ${token}`);
            if (with_user.get("x-goog-user-project") == null) {
                if own quota: string = root.internal.gcp_quota_project_id(document) {
                    own _ = with_user.set("x-goog-user-project", quota);
                }
            }
        }
        null
    };
    baml.http.Request {
        method: "POST",
        url: url,
        headers: own with_user,
        body: body,
    }
}

function vertex_invoke(c: root.VertexClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    own req = ai.LlmTimeoutOptions._resolve(c.timeout)._apply(vertex_render(c, input));
    if (_vertex_publisher(c) == "anthropic") {
        own sent = ai.wire.send_as_with_wire<anthropic.internal.Response>(
            req,
            ai.events.ModelKey {
                provider: c.provider(),
                model: c.model,
            },
            capture_wire = c.capture_wire,
        );
        return ai.internal.with_own_call(
            anthropic.internal.parse(sent.value),
            sent.call.clone(),
            anthropic.internal.usage(sent.value),
            c.model,
            sent.value.model,
        );
    }
    own seq = input.journal.entries().length();
    own sent = ai.wire.send_as_with_wire<root.internal.GmResponse>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    ai.internal.with_own_call(
        root.internal.parse(sent.value, seq, provider = "vertex"),
        sent.call.clone(),
        root.internal._gm_usage(sent.value.usageMetadata),
        c.model,
        sent.value.modelVersion,
    )
}

function _vertex_decode_batch(batch: string) -> ai.stream.Event[] {
    root.internal._gm_decode_batch(batch, "vertex")
}

function vertex_invoke_stream(
    c: root.VertexClient,
    input: ai.ModelTurnInput,
) -> ai.stream.TurnStream {
    own limits = ai.LlmTimeoutOptions._resolve(c.timeout);
    own req = limits._apply(_vertex_request(c, input, true, preview = false));
    own started = baml.time.Instant.now();
    own sse = root.internal._gm_open_sse(req, "vertex");
    own sse_status = sse.status_code;
    own sse_headers = sse.headers.clone();
    own stream = if (_vertex_publisher(c) == "anthropic") {
        own state = baml.sync.Mutex.new(anthropic.internal.AnthStreamState.new());
        ai.stream.TurnStream.from_sse(
            own sse,
            (batch: string) -> ai.stream.Event[] |own state| {
                state.with((mut s) -> {
                    anthropic.internal.decode_batch(batch, mut s) catch_all (e) {
                        _ => throw ai.errors.normalize(own e),
                    }
                })
            },
            require_terminal = "vertex",
            timeout_options = limits,
            dispatched = started,
        )
    } else {
        ai.stream.TurnStream.from_sse(
            own sse,
            (batch: string) -> ai.stream.Event[] {
                _vertex_decode_batch(batch) catch_all (e) {
                    _ => throw ai.errors.normalize(own e),
                }
            },
            require_terminal = "vertex",
            timeout_options = limits,
            dispatched = started,
        )
    };
    own call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: started.clone(),
            duration: null,
            ttft: null,
        },
        http_request: if (c.capture_wire) {
            baml.http.Request {
                method: req.method,
                // Express mode signs the request with `?key=…` in the URL.
                url: ai.wire.redact_url_secrets(req.url),
                headers: ai.wire.redact_request_headers(req.headers),
                body: req.body,
            }
        } else {
            null
        },
        http_response: ai.events.HttpResponse {
            status: sse_status,
            headers: own sse_headers,
            body: null,
        },
        sse_responses: if (c.capture_wire) { [] } else { null },
    };
    stream._wire_call = call;
    stream._requested_model = c.model;
    stream._call_started = started;
    stream._ttft_from = baml.time.Instant.now();
    stream._capture_sse = c.capture_wire;
    stream
}
