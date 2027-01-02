class GwImagesRequest {
    prompt: string,
    n: int?,
    size: string?,
    aspectRatio: string?,
    seed: int?,
    files: GwImagesFile[]?,
}

/// One `files[]` element — the AI SDK's `ImageModelV4File`, which is a union of
/// `{type:"file", mediaType, data}` (base64 bytes) and `{type:"url", url}`.
/// Modeled as one class whose null fields are dropped before serialization, so
/// each element reaches the wire as exactly one of those two shapes.
///
/// (`mask`, the other editing input, has no first-class field: it is one image
/// and rides through `request_body` as `{"mask": {...}}`.)
class GwImagesFile {
    type: string,
    mediaType: string?,
    data: string?,
    url: string?,
    implements baml.Clone {}
}

class GwImagesInput {
    text: string,
    files: GwImagesFile[],
}

class GwImagesUsage {
    inputTokens: int?,
    outputTokens: int?,
    totalTokens: int?,
}

/// One `warnings[]` element. The protocol's warning is a discriminated union —
/// `{type:"unsupported"|"compatibility", feature, details?}`,
/// `{type:"deprecated", setting, message}`, `{type:"other", message}` — flattened
/// here into one all-optional class so an unfamiliar variant still decodes.
class GwImagesWarning {
    type: string?,
    feature: string?,
    details: string?,
    setting: string?,
    message: string?,
}

/// The response envelope. `images` is a list of base64 payloads (some gateway
/// providers return `data:` URLs); `providerMetadata` is an opaque per-provider
/// blob and stays `json`.
class GwImagesResponse {
    images: string[]?,
    warnings: GwImagesWarning[]?,
    providerMetadata: baml.json.json?,
    usage: GwImagesUsage?,
}

function _gw_images_drop_nulls(own value: baml.json.json) -> baml.json.json {
    match (own value) {
        own object: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            for (own (key, entry) in object.entries()) {
                match (entry) {
                    null => null,
                    _ => {
                        own _ = out.set(key, _gw_images_drop_nulls(own entry));
                        null
                    },
                };
            }
            out
        },
        own items: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (own item in items) {
                out.push(_gw_images_drop_nulls(own item));
            }
            out
        },
        own other => other,
    }
}

function _gw_images_media_rejected(kind: string) -> ai.errors.InvalidRequest {
    own detail = `Images API only supports text and image prompts; found ${kind} input`;
    ai.errors.InvalidRequest {
        provider: "ai-gateway-images",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

function _gw_images_file(media: ai.MediaPart, preview: bool = false) -> GwImagesFile {
    own resolved = if (preview) {
        ai.wire.resolve_media_preview(media)
    } else {
        ai.wire.resolve_media(media, false)
    };
    if own encoded: string = resolved.base64 {
        return GwImagesFile {
            type: "file",
            mediaType: resolved.mime_type,
            data: encoded,
            url: null,
        };
    }
    if own location: string = resolved.url {
        return GwImagesFile {
            type: "url",
            mediaType: null,
            data: null,
            url: location,
        };
    }
    throw ai.errors.InvalidRequest {
        provider: "ai-gateway-images",
        status_code: null,
        detail: "image input carried no base64 content, file, or URL",
        raw_body: null,
    };
}

/// (internal) Collect a turn into the endpoint's two inputs: text blocks trimmed into
/// `parts` (blanks dropped), image blocks into `files` — how this endpoint
/// does image editing / variations (image-model protocol v4) — at every
/// position. The other media kinds have no representation and are rejected.
function _gw_images_collect(
    blocks: ai.content.Block[],
    mut parts: string[],
    mut files: GwImagesFile[],
    preview: bool = false,
) -> void {
    for (borrow block in blocks) {
        match (block) {
            borrow text: ai.content.Text => {
                own trimmed = text.text.trim();
                if (trimmed != "") {
                    parts.push(trimmed);
                }
                null
            },
            borrow media: ai.content.Media => {
                match (media.kind()) {
                    "image" => {
                        files.push(_gw_images_file(media.media, preview = preview));
                        null
                    },
                    _ => {
                        throw _gw_images_media_rejected(media.kind());
                    },
                }
            },
        };
    }
}

function _gw_images_input(
    prompt: ai.Prompt,
    journal: ai.Journal,
    preview: bool = false,
) -> GwImagesInput {
    own parts: string[] = [];
    own files: GwImagesFile[] = [];
    for (borrow message in prompt.messages()) {
        _gw_images_collect(
            ai.wire.prompt_blocks(message),
            mut parts,
            mut files,
            preview = preview,
        );
    }
    for (borrow event in journal.entries()) {
        if borrow user: ai.events.UserMessage = event {
            _gw_images_collect(user.content, mut parts, mut files, preview = preview);
        }
    }
    own joined = parts.join("\n\n");
    if (joined == "") {
        throw ai.errors.InvalidRequest {
            provider: "ai-gateway-images",
            status_code: null,
            detail: "Images API request requires a text prompt",
            raw_body: null,
        };
    }
    GwImagesInput {
        text: joined,
        files: own files,
    }
}

function _gw_images_trim_slash(url: string) -> string {
    if (url.ends_with("/")) {
        return url.slice(0, url.length() - 1);
    }
    url
}

function _gw_images_escape_query(raw: string) -> string {
    own escaped = raw
        .replace_all("%", "%25")
        .replace_all(" ", "%20")
        .replace_all("&", "%26")
        .replace_all("+", "%2B")
        .replace_all("=", "%3D")
        .replace_all("?", "%3F")
        .replace_all("#", "%23");
    escaped
}

function _gw_images_with_query(url: string, params: map<string, string>?) -> string {
    own pairs: string[] = [];
    if borrow configured: map<string, string> = params {
        for (own (key, entry_value) in configured.entries()) {
            pairs.push(
                `${_gw_images_escape_query(key)}=${_gw_images_escape_query(entry_value)}`,
            );
        }
    }
    if (pairs.length() == 0) {
        return url;
    }
    own separator = if (url.includes("?")) { "&" } else { "?" };
    `${url}${separator}${pairs.join("&")}`
}

/// (internal) Gateway protocol headers, then the user's `headers` (lowercased), then auth —
/// `authorization` + `ai-gateway-auth-method` are applied last so a passthrough
/// header cannot silently unset the credential.
function _gw_images_headers(
    c: root.AiGatewayImageClient,
    preview: bool = false,
) -> map<string, string> {
    own headers: map<string, string> = {
        "content-type": "application/json",
        "ai-gateway-protocol-version": "0.0.1",
        "ai-image-model-specification-version": "4",
        "ai-model-id": c.model,
    };
    if borrow extra: map<string, string> = c.headers {
        for (own (name, entry_value) in extra.entries()) {
            own _ = headers.set(name.to_lower_case(), entry_value);
        }
    }
    if (!preview) {
        own _ = headers.set("authorization", `Bearer ${c.resolved_api_key()}`);
        own _ = headers.set("ai-gateway-auth-method", "api-key");
    }
    headers
}

function gateway_images_render(
    c: root.AiGatewayImageClient,
    input: ai.ModelTurnInput,
    preview: bool = false,
) -> baml.http.Request {
    if (!input.toolbox.is_empty()) {
        throw ai.errors.InvalidRequest {
            provider: "ai-gateway-images",
            status_code: null,
            detail: "the gateway image endpoint has no tool calling; run tools with a chat client instead",
            raw_body: null,
        };
    }
    own journal = ai.wire.sanitize_for_client(input.journal, "ai-gateway-images", c.model);
    own lowered = _gw_images_input(
        (input.prompt)(ai.internal.build_output_format(input.output_type)),
        journal,
        preview = preview,
    );
    own files: GwImagesFile[]? = if (lowered.files.length() == 0) {
        null
    } else {
        lowered.files.clone()
    };
    own request = GwImagesRequest {
        prompt: lowered.text,
        n: c.n ?? 1,
        size: c.size,
        aspectRatio: c.aspect_ratio,
        seed: c.seed,
        files: own files,
    };
    own base = _gw_images_drop_nulls(baml.json.from(request));
    own merged = ai.wire.merge_request_body(base, c.request_body);
    own url = _gw_images_with_query(
        `${_gw_images_trim_slash(c.resolved_base_url() ?? "https://ai-gateway.vercel.sh/v4/ai")}/image-model`,
        c.query_params,
    );
    baml.http.Request {
        method: "POST",
        url: url,
        headers: _gw_images_headers(c, preview = preview),
        body: baml.json.stringify(merged),
    }
}

/// (internal) The first `outputFormat` anywhere in a JSON blob. Gateway providers nest it
/// under their own name (`providerOptions.blackForestLabs.outputFormat`), and
/// the response echoes provider settings back under `providerMetadata`, so the
/// search is structural rather than path-based.
function _gw_images_find_output_format(value: baml.json.json?) -> string? {
    if borrow object: map<string, baml.json.json> = value {
        for (own (key, entry) in object.entries()) {
            if (key == "outputFormat" || key == "output_format") {
                if borrow name: string = entry {
                    return name;
                }
            }
            if own nested: string = _gw_images_find_output_format(entry) {
                return nested;
            }
        }
    }
    null
}

function _gw_images_mime(format: string?) -> string {
    own normalized = (format ?? "png").to_lower_case();
    match (normalized) {
        "jpeg" | "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    }
}

/// (internal) One `images[]` element as an image value. Raw base64 is the documented shape;
/// a `data:<mime>;base64,` payload carries its own MIME type and wins. A `data:`
/// URL in any OTHER encoding (percent-escaped bytes) is a parse failure, not
/// base64 — storing the URL text as the image's payload would hand user code
/// bytes that are not the image.
function _gw_images_value(encoded: string, fallback_mime: string) -> image {
    if (encoded.starts_with("data:")) {
        if own marker: int = encoded.index_of(";base64,") {
            own mime = encoded.slice(5, marker);
            own data = encoded.slice(marker + 8, encoded.length());
            return baml.media.Image.from_base64(data, mime);
        }
        own preview = if (encoded.length() > 48) {
            `${encoded.slice(0, 48)}...`
        } else {
            encoded
        };
        throw ai.errors.InvalidResponse {
            provider: "ai-gateway-images",
            message: `images[] carried a data: URL with no ;base64, marker: ${preview}`,
            raw_body: encoded,
            status_code: null,
        };
    }
    baml.media.Image.from_base64(encoded, fallback_mime)
}

function gateway_images_warning_text(warning: GwImagesWarning) -> string {
    own subject = warning.feature ?? warning.setting;
    own detail = warning.details ?? warning.message;
    own head = `ai-gateway-images: ${warning.type ?? "other"} warning`;
    own named = if own subject_name: string = subject {
        `${head} for ${subject_name}`
    } else {
        head
    };
    if own text: string = detail {
        `${named}: ${text}`
    } else {
        named
    }
}

function gateway_images_parse(
    c: root.AiGatewayImageClient,
    resp: GwImagesResponse,
) -> ai.ModelTurn {
    if borrow warnings: GwImagesWarning[] = resp.warnings {
        for (borrow warning in warnings) {
            log.warn(gateway_images_warning_text(warning));
        }
    }
    own requested = _gw_images_find_output_format(resp.providerMetadata)
        ?? _gw_images_find_output_format(c.request_body);
    own fallback_mime = _gw_images_mime(requested);
    own content: ai.content.ModelBlock[] = [];
    if borrow images: string[] = resp.images {
        for (borrow encoded in images) {
            if (encoded.trim() != "") {
                content.push(
                    ai.content.Media.new(value = _gw_images_value(encoded, fallback_mime)),
                );
            }
        }
    }
    if (content.length() == 0) {
        throw ai.errors.InvalidResponse {
            provider: "ai-gateway-images",
            message: "response contained no images in images[]",
            raw_body: baml.json.stringify(resp),
            status_code: null,
        };
    }
    ai.ModelTurn {
        calls: [],
        child_turns: [],
        content: own content,
        stop_reason: ai.content.StopReason.Complete,
    }
}

function gateway_images_usage(resp: GwImagesResponse) -> ai.events.Usage? {
    if borrow reported: GwImagesUsage = resp.usage {
        ai.events.Usage {
            input_tokens: reported.inputTokens,
            output_tokens: reported.outputTokens,
            cached_input_tokens: null,
            reasoning_tokens: null,
        }
    } else {
        null
    }
}

function gateway_images_invoke(
    c: root.AiGatewayImageClient,
    input: ai.ModelTurnInput,
) -> ai.ModelTurn {
    own req = ai.LlmTimeoutOptions._resolve(c.timeout)._apply(
        gateway_images_render(c, input, preview = false),
    );
    own sent = ai.wire.send_as_with_wire<GwImagesResponse>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    ai.internal.with_own_call(
        gateway_images_parse(c, sent.value),
        sent.call.clone(),
        gateway_images_usage(sent.value),
        c.model,
        null,
    )
}
