class GwImagesRequest {
    prompt: string,
    n: int?,
    size: string?,
    aspectRatio: string?,
    seed: int?,
    files: GwImagesFile[]?,
}

class GwImagesFile {
    type: string,
    mediaType: string?,
    data: string?,
    url: string?,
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

class GwImagesWarning {
    type: string?,
    feature: string?,
    details: string?,
    setting: string?,
    message: string?,
}

class GwImagesResponse {
    images: string[]?,
    warnings: GwImagesWarning[]?,
    providerMetadata: baml.json.json?,
    usage: GwImagesUsage?,
}

function _gw_images_drop_nulls(value: baml.json.json) -> baml.json.json {
    match (value) {
        let object: map<string, baml.json.json> => {
            let out: map<string, baml.json.json> = {};
            for (let (let key, let entry) in object.entries()) {
                match (entry) {
                    null => null,
                    _ => {
                        let _ = out.set(key, _gw_images_drop_nulls(entry));
                        null
                    },
                };
            }
            out
        },
        let items: baml.json.json[] => {
            let out: baml.json.json[] = [];
            for (let item in items) {
                out.push(_gw_images_drop_nulls(item));
            }
            out
        },
        _ => value,
    }
}

function _gw_images_media_rejected(kind: string) -> ai.errors.InvalidRequest {
    let detail = `Images API only supports text and image prompts; found ${kind} input`;
    ai.errors.InvalidRequest {
        provider: "ai-gateway-images",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

function _gw_images_file(media: ai.MediaPart, preview: bool = false) -> GwImagesFile {
    let resolved = if (preview) {
        ai.wire.resolve_media_preview(media)
    } else {
        ai.wire.resolve_media(media, false)
    };
    if let encoded: string = resolved.base64 {
        return GwImagesFile {
            type: "file",
            mediaType: resolved.mime_type,
            data: encoded,
            url: null,
        };
    }
    if let location: string = resolved.url {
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

function _gw_images_collect(
    blocks: ai.content.Block[],
    parts: string[],
    files: GwImagesFile[],
    preview: bool = false,
) -> void {
    for (let block in blocks) {
        match (block) {
            let text: ai.content.Text => {
                let trimmed = text.text.trim();
                if (trimmed != "") {
                    parts.push(trimmed);
                }
                null
            },
            let media: ai.content.Media => {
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
    let parts: string[] = [];
    let files: GwImagesFile[] = [];
    for (let message in prompt.messages()) {
        _gw_images_collect(
            ai.wire.prompt_blocks(message),
            parts,
            files,
            preview = preview,
        );
    }
    for (let event in journal.entries()) {
        if let user: ai.events.UserMessage = event {
            _gw_images_collect(user.content, parts, files, preview = preview);
        }
    }
    let joined = parts.join("\n\n");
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
        files: files,
    }
}

function _gw_images_trim_slash(url: string) -> string {
    if (url.ends_with("/")) {
        return url.slice(0, url.length() - 1);
    }
    url
}

function _gw_images_escape_query(raw: string) -> string {
    let escaped = raw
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
    let pairs: string[] = [];
    if let configured: map<string, string> = params {
        for (let (let key, let entry_value) in configured.entries()) {
            pairs.push(
                `${_gw_images_escape_query(key)}=${_gw_images_escape_query(entry_value)}`,
            );
        }
    }
    if (pairs.length() == 0) {
        return url;
    }
    let separator = if (url.includes("?")) { "&" } else { "?" };
    `${url}${separator}${pairs.join("&")}`
}

function _gw_images_headers(
    c: root.AiGatewayImageClient,
    preview: bool = false,
) -> map<string, string> {
    let headers: map<string, string> = {
        "content-type": "application/json",
        "ai-gateway-protocol-version": "0.0.1",
        "ai-image-model-specification-version": "4",
        "ai-model-id": c.model,
    };
    if let extra: map<string, string> = c.headers {
        for (let (let name, let entry_value) in extra.entries()) {
            let _ = headers.set(name.to_lower_case(), entry_value);
        }
    }
    if (!preview) {
        let _ = headers.set("authorization", `Bearer ${c.resolved_api_key()}`);
        let _ = headers.set("ai-gateway-auth-method", "api-key");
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
    let journal = ai.wire.sanitize_for_client(input.journal, "ai-gateway-images", c.model);
    let lowered = _gw_images_input(
        (input.prompt)(ai.internal.build_output_format(input.output_type)),
        journal,
        preview = preview,
    );
    let files: GwImagesFile[]? = if (lowered.files.length() == 0) {
        null
    } else {
        lowered.files
    };
    let request = GwImagesRequest {
        prompt: lowered.text,
        n: c.n ?? 1,
        size: c.size,
        aspectRatio: c.aspect_ratio,
        seed: c.seed,
        files: files,
    };
    let base = _gw_images_drop_nulls(baml.json.from(request));
    let merged = ai.wire.merge_request_body(base, c.request_body);
    let url = _gw_images_with_query(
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

function _gw_images_find_output_format(value: baml.json.json?) -> string? {
    if let object: map<string, baml.json.json> = value {
        for (let (let key, let entry) in object.entries()) {
            if (key == "outputFormat" || key == "output_format") {
                if let name: string = entry {
                    return name;
                }
            }
            if let nested: string = _gw_images_find_output_format(entry) {
                return nested;
            }
        }
    }
    null
}

function _gw_images_mime(format: string?) -> string {
    let normalized = (format ?? "png").to_lower_case();
    match (normalized) {
        "jpeg" | "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    }
}

function _gw_images_value(encoded: string, fallback_mime: string) -> image {
    if (encoded.starts_with("data:")) {
        if let marker: int = encoded.index_of(";base64,") {
            let mime = encoded.slice(5, marker);
            let data = encoded.slice(marker + 8, encoded.length());
            return baml.media.Image.from_base64(data, mime);
        }
        let preview = if (encoded.length() > 48) {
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
    let subject = warning.feature ?? warning.setting;
    let detail = warning.details ?? warning.message;
    let head = `ai-gateway-images: ${warning.type ?? "other"} warning`;
    let named = if let subject_name: string = subject {
        `${head} for ${subject_name}`
    } else {
        head
    };
    if let text: string = detail {
        `${named}: ${text}`
    } else {
        named
    }
}

function gateway_images_parse(
    c: root.AiGatewayImageClient,
    resp: GwImagesResponse,
) -> ai.ModelTurn {
    let warnings: GwImagesWarning[] = resp.warnings ?? [];
    for (let warning in warnings) {
        log.warn(gateway_images_warning_text(warning));
    }
    let requested = _gw_images_find_output_format(resp.providerMetadata)
        ?? _gw_images_find_output_format(c.request_body);
    let fallback_mime = _gw_images_mime(requested);
    let images: string[] = resp.images ?? [];
    let content: ai.content.ModelBlock[] = [];
    for (let encoded in images) {
        if (encoded.trim() != "") {
            content.push(
                ai.content.Media.new(value = _gw_images_value(encoded, fallback_mime)),
            );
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
        content: content,
        stop_reason: ai.content.StopReason.Complete,
    }
}

function gateway_images_usage(resp: GwImagesResponse) -> ai.events.Usage? {
    if let reported: GwImagesUsage = resp.usage {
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
    let req = ai.LlmTimeoutOptions._resolve(c.timeout)._apply(
        gateway_images_render(c, input, preview = false),
    );
    let sent = ai.wire.send_as_with_wire<GwImagesResponse>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    ai.internal.with_own_call(
        gateway_images_parse(c, sent.value),
        sent.call,
        gateway_images_usage(sent.value),
        c.model,
        null,
    )
}
