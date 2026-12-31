/// POST /v1/images/generations. `prompt` and `model` always ride; everything
/// else is optional and omitted when the client left it unset.
///
///   * `response_format` (`url` | `b64_json`) is a dall-e-only parameter — the
///     GPT image models always return base64 and reject the field, so the
///     client omits it for them and defaults it to `b64_json` elsewhere (we need
///     bytes, and the dall-e default is `url`).
///   * `output_format` / `output_compression` / `background` / `moderation` are
///     GPT-image-only; `style` is dall-e-3-only. The client sends what it was
///     given and lets the API reject impossible combinations, rather than
///     encoding a model table that goes stale.
class OaImagesRequest {
    model: string,
    prompt: string,
    n: int?,
    size: string?,
    quality: string?,
    background: string?,
    output_format: string?,
    output_compression: int?,
    moderation: string?,
    style: string?,
    user: string?,
    response_format: string?,
}

/// One element of `data[]`. `b64_json` is what the GPT image models always
/// return; `url` appears only when a dall-e request asked for it (the link
/// expires after 60 minutes, so `_oai_images_fetch_inline` pulls the bytes
/// before the value leaves the client); `revised_prompt` is dall-e-3's
/// rewritten prompt.
class OaImageDatum {
    b64_json: string?,
    url: string?,
    revised_prompt: string?,
}

class OaImagesInputTokensDetails {
    text_tokens: int?,
    image_tokens: int?,
}

class OaImagesUsage {
    input_tokens: int?,
    output_tokens: int?,
    total_tokens: int?,
    input_tokens_details: OaImagesInputTokensDetails?,
}

class OaImagesResponse {
    created: int?,
    data: OaImageDatum[]?,
    background: string?,
    output_format: string?,
    size: string?,
    quality: string?,
    usage: OaImagesUsage?,
}

/// (internal) The client's canonical id, shared by `ai.Client.id` and the error paths.
/// (internal) Drop every null-valued key, recursively. A typed request class serializes
/// its unset options as explicit nulls; the Images API wants them absent (and
/// `merge_request_body`'s null-deletes-a-key contract only makes sense against a
/// null-free base).
function _oai_images_drop_nulls(value: baml.json.json) -> baml.json.json {
    match (value) {
        let object: map<string, baml.json.json> => {
            let out: map<string, baml.json.json> = {};
            for (let (let key, let entry) in object.entries()) {
                match (entry) {
                    null => null,
                    _ => {
                        let _ = out.set(key, _oai_images_drop_nulls(entry));
                        null
                    },
                };
            }
            out
        },
        let items: baml.json.json[] => {
            let out: baml.json.json[] = [];
            for (let item in items) {
                out.push(_oai_images_drop_nulls(item));
            }
            out
        },
        _ => value,
    }
}

function _oai_images_media_rejected(kind: string) -> ai.errors.InvalidRequest {
    let detail = `Images API only supports text prompts; found ${kind} input`;
    ai.errors.InvalidRequest {
        provider: "openai-images",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

function _oai_images_collect(blocks: ai.content.Block[], parts: string[]) -> void {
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
                throw _oai_images_media_rejected(media.kind());
            },
        };
    }
}

function _oai_images_prompt_text(prompt: ai.Prompt, journal: ai.Journal) -> string {
    let parts: string[] = [];
    for (let message in prompt.messages()) {
        _oai_images_collect(ai.wire.prompt_blocks(message), parts);
    }
    for (let event in journal.entries()) {
        if let user: ai.events.UserMessage = event {
            _oai_images_collect(user.content, parts);
        }
    }
    let joined = parts.join("\n\n");
    if (joined == "") {
        throw ai.errors.InvalidRequest {
            provider: "openai-images",
            status_code: null,
            detail: "Images API request requires a text prompt",
            raw_body: null,
        };
    }
    joined
}

function _oai_images_response_format(model: string, explicit: string?) -> string? {
    if let chosen: string = explicit {
        return chosen;
    }
    if (model.starts_with("gpt-image")) {
        return null;
    }
    "b64_json"
}

function _oai_images_trim_slash(url: string) -> string {
    if (url.ends_with("/")) {
        return url.slice(0, url.length() - 1);
    }
    url
}

function _oai_images_escape_query(raw: string) -> string {
    let escaped = raw
        .replace_all("%", "%25")
        .replace_all(" ", "%20")
        .replace_all("&", "%26")
        .replace_all("=", "%3D")
        .replace_all("?", "%3F")
        .replace_all("#", "%23");
    escaped
}

function _oai_images_with_query(url: string, params: map<string, string>?) -> string {
    let pairs: string[] = [];
    if let configured: map<string, string> = params {
        for (let (let key, let entry_value) in configured.entries()) {
            pairs.push(
                `${_oai_images_escape_query(key)}=${_oai_images_escape_query(entry_value)}`,
            );
        }
    }
    if (pairs.length() == 0) {
        return url;
    }
    let separator = if (url.includes("?")) { "&" } else { "?" };
    `${url}${separator}${pairs.join("&")}`
}

/// (internal) Provider defaults, then the user's `headers` (lowercased, as the HTTP layer
/// stores them), then auth for a live request. A preview leaves user-supplied
/// auth intact without resolving or exposing the configured credential.
function _oai_images_headers(c: root.ImageClient, preview: bool = false) -> map<string, string> {
    let headers: map<string, string> = { "content-type": "application/json" };
    if let extra: map<string, string> = c.headers {
        for (let (let name, let entry_value) in extra.entries()) {
            let _ = headers.set(name.to_lower_case(), entry_value);
        }
    }
    if (!preview) {
        let _ = headers.set("authorization", `Bearer ${c.resolved_api_key()}`);
    }
    headers
}

function images_render(
    c: root.ImageClient,
    input: ai.ModelTurnInput,
    preview: bool = false,
) -> baml.http.Request {
    if (!input.toolbox.is_empty()) {
        throw ai.errors.InvalidRequest {
            provider: "openai-images",
            status_code: null,
            detail: "the Images API has no tool calling; run tools with a chat client instead",
            raw_body: null,
        };
    }
    let journal = ai.wire.sanitize_for_client(input.journal, "openai-images", c.model);
    // The schema block an ordinary client injects is noise for an image
    // endpoint (`Return an image output.` is the only shape it can produce),
    // so the rendered prompt carries the authored text alone.
    let text = _oai_images_prompt_text(
        (input.prompt)(ai.internal.build_output_format(input.output_type)),
        journal,
    );
    let request = OaImagesRequest {
        model: c.model,
        prompt: text,
        n: c.n,
        size: c.size,
        quality: c.quality,
        background: c.background,
        output_format: c.output_format,
        output_compression: c.output_compression,
        moderation: c.moderation,
        style: c.style,
        user: c.user,
        response_format: _oai_images_response_format(c.model, c.response_format),
    };
    let base = _oai_images_drop_nulls(baml.json.from(request));
    let merged = ai.wire.merge_request_body(base, c.request_body);
    let url = _oai_images_with_query(
        `${_oai_images_trim_slash(c.resolved_base_url() ?? "https://api.openai.com/v1")}/images/generations`,
        c.query_params,
    );
    baml.http.Request {
        method: "POST",
        url: url,
        headers: _oai_images_headers(c, preview = preview),
        body: baml.json.stringify(merged),
    }
}

function _oai_images_mime(format: string?) -> string {
    let normalized = (format ?? "png").to_lower_case();
    match (normalized) {
        "jpeg" | "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    }
}

function _oai_images_fetch_inline(location: string, fallback_mime: string) -> image {
    let response = baml.http.fetch(location) catch_all (e) {
        let timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw ai.errors.NetworkFailure {
                status_code: null,
                provider: "openai-images",
                detail: ai.wire.redact_url_secrets(
                    `fetching the generated image at ${location} failed: ${e.to_string()}`,
                ),
                raw_body: null,
            };
        },
    };
    if (!response.ok()) {
        throw ai.errors.NetworkFailure {
            status_code: null,
            provider: "openai-images",
            detail: ai.wire.redact_url_secrets(
                `fetching the generated image at ${location} returned HTTP ${response.status_code}`,
            ),
            raw_body: null,
        };
    }
    let reported = (response.headers.get("content-type") ?? "")
        .split(";")
        .at(0)
        ?? "";
    let mime = if (reported.trim() == "") {
        fallback_mime
    } else {
        reported.trim()
    };
    baml.media.Image.from_base64(response.bytes().to_base64(), mime)
}

function _oai_images_block(datum: OaImageDatum, mime: string) -> ai.content.Media? {
    if let encoded: string = datum.b64_json {
        return ai.content.Media.new(
            value = baml.media.Image.from_base64(encoded, mime),
            revised_prompt = datum.revised_prompt,
        );
    }
    if let location: string = datum.url {
        return ai.content.Media.new(
            value = _oai_images_fetch_inline(location, mime),
            revised_prompt = datum.revised_prompt,
        );
    }
    null
}

function images_parse(c: root.ImageClient, resp: OaImagesResponse) -> ai.ModelTurn {
    let mime = _oai_images_mime(resp.output_format ?? c.output_format);
    let data: OaImageDatum[] = resp.data ?? [];
    let content: ai.content.ModelBlock[] = [];
    for (let datum in data) {
        if let block: ai.content.Media = _oai_images_block(datum, mime) {
            content.push(block);
        }
    }
    if (content.length() == 0) {
        throw ai.errors.InvalidResponse {
            provider: "openai-images",
            message: "the images response contained no image data in data[]",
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

function images_usage(resp: OaImagesResponse) -> ai.events.Usage? {
    if let reported: OaImagesUsage = resp.usage {
        ai.events.Usage {
            input_tokens: reported.input_tokens,
            output_tokens: reported.output_tokens,
            cached_input_tokens: null,
            reasoning_tokens: null,
        }
    } else {
        null
    }
}

function images_invoke(c: root.ImageClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    let req = ai.LlmTimeoutOptions._resolve(c.timeout)._apply(images_render(c, input));
    let sent = ai.wire.send_as_with_wire<OaImagesResponse>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    ai.internal.with_own_call(
        images_parse(c, sent.value),
        sent.call,
        images_usage(sent.value),
        c.model,
        null,
    )
}
