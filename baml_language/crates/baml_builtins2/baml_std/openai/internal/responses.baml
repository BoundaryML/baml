class OaInputText {
    type: string,
    text: string,
}

class OaOutputText {
    type: string,
    text: string,
}

class OaInputImage {
    type: string,
    image_url: string?,
    file_id: string?,
    detail: string?,
}

class OaAudioPayload {
    data: string,
    format: string,
}

class OaInputAudio {
    type: string,
    input_audio: OaAudioPayload,
}

class OaInputFile {
    type: string,
    filename: string?,
    file_data: string?,
    file_url: string?,
    file_id: string?,
}

type OaInputPart = OaInputText | OaOutputText | OaInputImage | OaInputAudio | OaInputFile;

class OaMessageItem {
    role: string,
    content: OaInputPart[],
}

class OaFunctionCallItem {
    type: string,
    call_id: string,
    name: string,
    arguments: string,
}

class OaFunctionCallOutputItem {
    type: string,
    call_id: string,
    output: string | OaInputPart[],
}

type OaInputItem = OaMessageItem | OaFunctionCallItem | OaFunctionCallOutputItem;

class OaFunctionTool {
    type: string,
    name: string,
    description: string,
    parameters: baml.json.json,
    strict: bool,
}

class OaBuiltinTool {
    type: string,
}

type OaTool = OaFunctionTool | OaBuiltinTool;

class OaToolChoiceObject {
    type: string,
}

class OaReasoningParams {
    effort: string?,
    summary: string?,
}

class OaTextParams {
    verbosity: string?,
    format: OaTextFormat?,
}

class OaTextFormat {
    type: string,
    name: string,
    strict: bool,
    schema: baml.json.json,
}

class OaResponsesRequest {
    model: string,
    input: OaInputItem[],
    store: bool,
    stream: bool?,
    temperature: float?,
    top_p: float?,
    max_output_tokens: int?,
    reasoning: OaReasoningParams?,
    text: OaTextParams?,
    parallel_tool_calls: bool?,
    tools: OaTool[]?,
    tool_choice: (string | OaToolChoiceObject)?,
}

class OaContentPart {
    type: string?,
    text: string?,
    refusal: string?,
}

class OaOutputItem {
    type: string,
    id: string?,
    status: string?,
    call_id: string?,
    name: string?,
    arguments: string?,
    content: OaContentPart[]?,
    summary: OaContentPart[]?,
    phase: string?,
    result: string?,
    revised_prompt: string?,
    output_format: string?,
}

class OaInputTokenDetails {
    cached_tokens: int?,
    cache_write_tokens: int?,
}

class OaOutputTokenDetails {
    reasoning_tokens: int?,
}

class OaUsage {
    input_tokens: int?,
    output_tokens: int?,
    total_tokens: int?,
    input_tokens_details: OaInputTokenDetails?,
    output_tokens_details: OaOutputTokenDetails?,
}

class OaIncompleteDetails {
    reason: string?,
}

class OaErrorBody {
    code: string?,
    message: string?,
    // OpenAI's error category (e.g. "insufficient_quota"); on billing errors
    // the specific `code` ("credit_balance_exhausted") only makes sense
    // together with this.
    type: string?,
}

class OaResponse {
    id: string?,
    model: string?,
    status: string?,
    output: OaOutputItem[]?,
    usage: OaUsage?,
    incomplete_details: OaIncompleteDetails?,
    error: OaErrorBody?,
}

/// (internal) Drop every null-valued map entry, recursively. The typed request classes
/// declare optional fields for everything the provider treats as absent, and
/// `to_json` renders an unset optional as an explicit null — which is not the
/// same request. This runs on the serialized typed request only, BEFORE the
/// user's `request_body` merge (where a null legitimately means "delete").
///
/// It is a TYPED-LAYER pass and must never be the last word on an open-ended
/// subtree: a tool's `parameters` is the caller's own JSON Schema, where
/// `"default": null` / `"const": null` are legitimate members rather than unset
/// optionals. Those subtrees are written back verbatim afterwards by
/// `_restore_tool_schemas`; `request_body` is merged after the prune and
/// never sees it at all.
function _prune_nulls(own value: baml.json.json) -> baml.json.json {
    match (own value) {
        own object: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            for (own (key, entry) in object.entries()) {
                match (entry) {
                    null => null,
                    _ => {
                        own _ = out.set(key, _prune_nulls(own entry));
                        null
                    },
                };
            }
            out
        },
        own items: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (own item in items) {
                out.push(_prune_nulls(own item));
            }
            out
        },
        own other => other,
    }
}

/// (internal) Put the caller's tool schemas back over the pruned body, verbatim. The
/// pruned `tools` array is positionally identical to the typed one (prune drops
/// map ENTRIES, never array elements), so tool i's schema goes back at index i.
/// Only `OaFunctionTool` carries a schema; a builtin tool has nothing to restore.
function _restore_tool_schemas(own body: baml.json.json, tools: OaTool[]?) -> baml.json.json {
    borrow list: OaTool[] = tools else {
        return body;
    };
    if (list.length() == 0) {
        return body;
    }
    own object: map<string, baml.json.json> = body else {
        return body;
    };
    if (!object.has("tools")) {
        return object;
    }
    own raw_tools = object.delete("tools");
    own updated_tools: baml.json.json = match (own raw_tools) {
        own wire: baml.json.json[] => {
            own rebuilt: baml.json.json[] = [];
            for (own (index, item) in wire.enumerate()) {
                own updated_item: baml.json.json = if (index < list.length()) {
                    match (list[index]) {
                        borrow fn: OaFunctionTool => {
                            match (own item) {
                                own entry: map<string, baml.json.json> => {
                                    own _ = entry.set("parameters", fn.parameters.clone());
                                    entry
                                },
                                own other => other,
                            }
                        },
                        _ => item,
                    }
                } else {
                    item
                };
                rebuilt.push(own updated_item);
            }
            rebuilt
        },
        own other => other,
    };
    own _ = object.set("tools", own updated_tools);
    object
}

function _percent_encode(raw: string) -> string {
    own out = "";
    for (borrow byte in raw.to_utf8().to_array()) {
        own unreserved = (byte >= 48 && byte <= 57)
            || (byte >= 65 && byte <= 90)
            || (byte >= 97 && byte <= 122)
            || byte == 45
            || byte == 46
            || byte == 95
            || byte == 126;
        if (unreserved) {
            out += baml.String.from_code_points([byte]);
        } else {
            out += "%" + baml.Uint8Array.from_array([byte]).to_hex().to_upper_case();
        }
    }
    out
}

function _file_name(source: string?) -> string {
    if own raw: string = source {
        own without_query = raw.split("?").at(0) ?? raw;
        own segments = without_query.split("/");
        own last = segments.at(segments.length() - 1) ?? "";
        if (last.trim() != "") {
            return last.trim();
        }
    };
    "document.pdf"
}

function _audio_format(mime_type: string) -> string {
    match (mime_type) {
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/webm" => "webm",
        _ => mime_type,
    }
}

function _media_role_error(kind: string, role: string) -> ai.errors.Failure {
    own detail = `OpenAI Responses only supports ${kind} input in user messages, found ${role}`;
    ai.errors.InvalidRequest {
        provider: "openai",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

/// (internal) One content block at `position` -> its typed input part. The Responses
/// API's input modalities, per position:
///
///   position    | text   | image  | pdf    | audio   | video
///   system      | Accept | Accept | Reject | Reject  | Reject
///   user        | Accept | Accept | Accept | Accept  | Reject
///   assistant   | Accept | Reject | Reject | Reject  | Reject
///   tool_result | Accept | Accept | Accept | Degrade | Reject
///
/// An image in a system message is kept for compatibility: the legacy lowering
/// accepted image parts in the system message a role-less prompt produced.
/// `function_call_output.output` takes text, image and file parts but no
/// audio, so audio in a tool result degrades into a user turn after the run of results
/// (`lower_journal`). There is no video input part at all.
function _lower_block(
    block: ai.content.Block,
    position: string,
    preview: bool = false,
) -> OaInputPart {
    match (block) {
        borrow text: ai.content.Text => {
            if (position == "assistant") {
                OaOutputText {
                    type: "output_text",
                    text: text.text,
                }
            } else {
                OaInputText {
                    type: "input_text",
                    text: text.text,
                }
            }
        },
        borrow media: ai.content.Media => {
            own user_input = position == "user" || position == "tool_result";
            match (ai.internal.modality(media.media)) {
                "image" => {
                    borrow image = media.media;
                    if (!user_input && position != "system") {
                        throw _media_role_error("image", position);
                    }
                    own resolved = if (preview) {
                        ai.wire.resolve_media_preview(image)
                    } else {
                        ai.wire.resolve_media(image, false)
                    };
                    own image_url = resolved.url
                        ?? `data:${resolved.mime_type};base64,${resolved.base64 ?? ""}`;
                    OaInputImage {
                        type: "input_image",
                        image_url: image_url,
                        file_id: null,
                        detail: "auto",
                    }
                },
                "audio" => {
                    borrow audio = media.media;
                    if (!user_input) {
                        throw _media_role_error("audio", position);
                    }
                    own resolved = if (preview) {
                        ai.wire.resolve_media_preview(audio)
                    } else {
                        ai.wire.resolve_media(audio, true)
                    };
                    if (preview && resolved.url != null) {
                        throw ai.errors.PreviewUnsupported {
                            provider: "openai",
                            detail: "OpenAI Responses audio input requires downloaded bytes during request preview",
                        };
                    }
                    OaInputAudio {
                        type: "input_audio",
                        input_audio: OaAudioPayload {
                            data: resolved.base64 ?? "",
                            format: _audio_format(resolved.mime_type),
                        },
                    }
                },
                "pdf" => {
                    borrow pdf = media.media;
                    if (!user_input) {
                        throw _media_role_error("PDF", position);
                    }
                    own resolved = if (preview) {
                        ai.wire.resolve_media_preview(pdf)
                    } else {
                        ai.wire.resolve_media(pdf, false)
                    };
                    own name = _file_name(pdf.name() ?? pdf.url());
                    if own url: string = resolved.url {
                        OaInputFile {
                            type: "input_file",
                            filename: name,
                            file_data: null,
                            file_url: url,
                            file_id: null,
                        }
                    } else {
                        OaInputFile {
                            type: "input_file",
                            filename: name,
                            file_data: `data:${resolved.mime_type};base64,${resolved.base64 ?? ""}`,
                            file_url: null,
                            file_id: null,
                        }
                    }
                },
                _ => {
                    borrow video = media.media;
                    throw ai.errors.InvalidRequest {
                        provider: "openai",
                        status_code: null,
                        detail: "OpenAI Responses does not support video prompt input",
                        raw_body: null,
                    };
                },
            }
        },
    }
}

function _lower_blocks(
    blocks: ai.content.Block[],
    position: string,
    preview: bool = false,
) -> OaInputPart[] {
    own content: OaInputPart[] = [];
    for (borrow block in blocks) {
        content.push(_lower_block(block, position, preview = preview));
    }
    content
}

class OaCacheBreakpoint {
    item: int,
    part: int,
    args: baml.json.json,
}

function lower_prompt(
    prompt: ai.Prompt,
    mut breakpoints: OaCacheBreakpoint[],
    default_cache_args: baml.json.json = null,
    preview: bool = false,
) -> OaInputItem[] {
    own items: OaInputItem[] = [];
    for (borrow message in prompt.messages()) {
        own role = match (message.role) {
            "" | "tool" => "user",
            _ => message.role,
        };
        own content: OaInputPart[] = [];
        for (own part in ai.wire.prompt_parts(message, default_cache_args = default_cache_args)) {
            match (own part) {
                own text: string => {
                    own block = ai.content.Text { text: text };
                    content.push(_lower_block(block, role, preview = preview));
                    null
                },
                own delimiter: ai.CacheDelimiter => {
                    if (content.length() > 0 && delimiter.args != null) {
                        own ai.CacheDelimiter { args } = delimiter;
                        breakpoints.push(OaCacheBreakpoint {
                            item: items.length(),
                            part: content.length() - 1,
                            args: own args,
                        });
                    }
                    null
                },
                own media: ai.MediaPart => {
                    own block = ai.content.Media {
                        media: own media,
                        provider_id: null,
                        revised_prompt: null,
                    };
                    content.push(_lower_block(block, role, preview = preview));
                    null
                },
            };
        }
        items.push(OaMessageItem {
            role: role,
            content: own content,
        });
    }
    items
}

function _set_cache_breakpoints_on_item(
    own item: baml.json.json,
    item_index: int,
    breakpoints: OaCacheBreakpoint[],
) -> baml.json.json {
    own message: map<string, baml.json.json> = item else {
        return item;
    };
    if (!message.has("content")) {
        return message;
    }
    own raw_content = message.delete("content");
    own updated_content: baml.json.json = match (own raw_content) {
        own parts: baml.json.json[] => {
            own rebuilt: baml.json.json[] = [];
            for (own (part_idx, part_item) in parts.enumerate()) {
                own updated_part: baml.json.json = match (own part_item) {
                    own part: map<string, baml.json.json> => {
                        for (borrow breakpoint in breakpoints) {
                            if (breakpoint.item == item_index && breakpoint.part == part_idx) {
                                own _ = part.set(
                                    "prompt_cache_breakpoint",
                                    breakpoint.args.clone(),
                                );
                            }
                        }
                        part
                    },
                    own other => other,
                };
                rebuilt.push(own updated_part);
            }
            rebuilt
        },
        own other => other,
    };
    own _ = message.set("content", own updated_content);
    message
}

/// (internal) Write each recorded cache breakpoint onto its content part. The prompt's
/// items are always the FIRST items of `input` (the journal's are appended
/// after), and the null-prune drops map entries, never array elements, so the
/// recorded indices still address the same parts.
///
/// Applied to the SERIALIZED body, after the null-prune, because `args` is the
/// caller's own JSON: an explicit null inside it is theirs, not an unset field.
/// A second breakpoint on the same part replaces the first.
function _apply_cache_breakpoints(
    own body: baml.json.json,
    breakpoints: OaCacheBreakpoint[],
) -> baml.json.json {
    if (breakpoints.length() == 0) {
        return body;
    }
    own object: map<string, baml.json.json> = body else {
        return body;
    };
    if (!object.has("input")) {
        return object;
    }
    own raw_input = object.delete("input");
    own updated_input: baml.json.json = match (own raw_input) {
        own items: baml.json.json[] => {
            own rebuilt: baml.json.json[] = [];
            for (own (idx, item) in items.enumerate()) {
                rebuilt.push(_set_cache_breakpoints_on_item(own item, idx, breakpoints));
            }
            rebuilt
        },
        own other => other,
    };
    own _ = object.set("input", own updated_input);
    object
}

function _tool_output(own parts: OaInputPart[]) -> string | OaInputPart[] {
    if (parts.length() == 0) {
        return "";
    }
    if (parts.length() == 1) {
        if borrow text: OaInputText = parts[0] {
            return text.text;
        }
    }
    parts
}

function lower_journal(j: ai.Journal, preview: bool = false) -> OaInputItem[] {
    own items: OaInputItem[] = [];
    for (borrow e in j.entries()) {
        match (e) {
            borrow u: ai.events.UserMessage => {
                own content = _lower_blocks(u.content, "user", preview = preview);
                if (content.length() > 0) {
                    items.push(OaMessageItem {
                        role: "user",
                        content: own content,
                    });
                }
                null
            },
            borrow a: ai.events.AssistantMessage => {
                for (borrow b in a.content) {
                    match (b) {
                        borrow content: ai.content.Block => {
                            items.push(OaMessageItem {
                                role: "assistant",
                                content: [_lower_block(content, "assistant", preview = preview)],
                            });
                            null
                        },
                        borrow use: ai.content.ToolUse => {
                            items.push(OaFunctionCallItem {
                                type: "function_call",
                                call_id: use.id,
                                name: use.name,
                                arguments: baml.json.stringify(use.args),
                            });
                            null
                        },
                        // ai.Reasoning does not round-trip yet: the API wants
                        // the encrypted item back, which ai.content.Reasoning
                        // does not carry.
                        borrow r: ai.content.Reasoning => null,
                    };
                }
                null
            },
            borrow c: ai.events.ToolCompleted => {
                items.push(OaFunctionCallOutputItem {
                    type: "function_call_output",
                    call_id: c.id,
                    output: _tool_output(
                        _lower_blocks(c.content, "tool_result", preview = preview),
                    ),
                });
                null
            },
            borrow f: ai.events.ToolFailed => {
                own err: map<string, unknown> = {};
                own _ = err.set("error", f.message);
                items.push(OaFunctionCallOutputItem {
                    type: "function_call_output",
                    call_id: f.id,
                    output: baml.json.stringify(err),
                });
                null
            },
            _ => null,
        };
    }
    items
}

function _wants_image(output_type: reflect.Type) -> bool {
    ai.internal._media_shape(output_type).ends_with(":image")
}

function _tools(toolbox: ai.tools.Toolbox, wants_image: bool) -> OaTool[]? {
    own tools: OaTool[] = [];
    for (borrow t in toolbox.list()) {
        tools.push(OaFunctionTool {
            type: "function",
            name: t.name,
            description: t.description,
            parameters: baml.json.from(t.input_schema),
            strict: false,
        });
    }
    if (wants_image) {
        tools.push(OaBuiltinTool {
            type: "image_generation",
        });
    }
    if (tools.length() == 0) {
        null
    } else {
        tools
    }
}

function _tool_choice(tools: OaTool[]?, wants_image: bool) -> (string | OaToolChoiceObject)? {
    if (wants_image) {
        return OaToolChoiceObject {
            type: "image_generation",
        };
    }
    match (tools) {
        null => null,
        _ => "auto",
    }
}

function _reasoning(c: root.ResponsesClient) -> OaReasoningParams? {
    if (c.reasoning_effort == null && c.reasoning_summary == null) {
        null
    } else {
        OaReasoningParams {
            effort: c.reasoning_effort,
            summary: c.reasoning_summary,
        }
    }
}

function _text(c: root.ResponsesClient, structured: StructuredOutput?) -> OaTextParams? {
    own format: OaTextFormat? = match (structured) {
        borrow plan: StructuredOutput => {
            OaTextFormat {
                type: "json_schema",
                name: plan.name(),
                strict: true,
                schema: plan.schema.clone(),
            }
        },
        null => null,
    };
    if (c.verbosity == null && format == null) {
        null
    } else {
        OaTextParams {
            verbosity: c.verbosity,
            format: own format,
        }
    }
}

function _restore_format_schema(
    own body: baml.json.json,
    structured: StructuredOutput?,
) -> baml.json.json {
    borrow plan: StructuredOutput = structured else {
        return body;
    };
    own object: map<string, baml.json.json> = body else {
        return body;
    };
    if (!object.has("text")) {
        return object;
    }
    own raw_text = object.delete("text");
    own updated_text: baml.json.json = match (own raw_text) {
        own text_obj: map<string, baml.json.json> => {
            if (text_obj.has("format")) {
                own raw_format = text_obj.delete("format");
                own updated_format: baml.json.json = match (own raw_format) {
                    own format: map<string, baml.json.json> => {
                        own _ = format.set("schema", plan.schema.clone());
                        format
                    },
                    own other => other,
                };
                own _ = text_obj.set("format", own updated_format);
            }
            text_obj
        },
        own other => other,
    };
    own _ = object.set("text", own updated_text);
    object
}

function _structured_output(
    c: root.ResponsesClient,
    input: ai.ModelTurnInput,
) -> StructuredOutput? {
    if (c.structured_output) {
        structured_output(input.output_type, c.provider())
    } else {
        null
    }
}

/// (internal) content-type, then the caller's headers (lowercased), then authorization —
/// credentials are the client's own business and always win.
function _headers(c: root.ResponsesClient, preview: bool = false) -> map<string, string> {
    own headers: map<string, string> = { "content-type": "application/json" };
    if borrow extra: map<string, string> = c.headers {
        for (own (name, entry_value) in extra.entries()) {
            own _ = headers.set(name.to_lower_case(), entry_value);
        }
    };
    if (!preview) {
        own _ = headers.set("authorization", `Bearer ${c.resolved_api_key()}`);
    }
    headers
}

function _url(c: root.ResponsesClient) -> string {
    own base = c.resolved_base_url() ?? "https://api.openai.com/v1";
    own trimmed = if (base.ends_with("/")) {
        base.slice(0, base.length() - 1)
    } else {
        base
    };
    own url = `${trimmed}/responses`;
    if borrow params: map<string, string> = c.query_params {
        own pairs: string[] = [];
        for (own (key, entry_value) in params.entries()) {
            pairs.push(`${_percent_encode(key)}=${_percent_encode(entry_value)}`);
        }
        if (pairs.length() > 0) {
            return `${url}?${pairs.join("&")}`;
        }
    };
    url
}

function render(c: root.ResponsesClient, input: ai.ModelTurnInput) -> baml.http.Request {
    _request(
        c,
        input,
        _structured_output(c, input),
        false,
        preview = false,
    )
}

/// The request one `render` would send. This path never downloads URLs;
/// provider-unsupported URL forms return PreviewUnsupported.
function preview(c: root.ResponsesClient, input: ai.ModelTurnInput) -> baml.http.Request {
    _request(
        c,
        input,
        _structured_output(c, input),
        false,
        preview = true,
    )
}

function _request(
    c: root.ResponsesClient,
    input: ai.ModelTurnInput,
    structured: StructuredOutput?,
    stream: bool,
    preview: bool = false,
) -> baml.http.Request {
    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    own breakpoints: OaCacheBreakpoint[] = [];
    own items = lower_prompt(
        prompt,
        mut breakpoints,
        default_cache_args = c.default_cache_args(),
        preview = preview,
    );
    own journal = ai.wire.degrade_tool_media(
        ai.wire.sanitize_for_client(input.journal, "openai", c.model),
        ["image", "pdf", "video"],
    );
    for (own item in lower_journal(journal, preview = preview)) {
        items.push(own item);
    }
    own wants_image = _wants_image(input.output_type);
    own tools = _tools(input.toolbox, wants_image);
    own tool_choice = _tool_choice(tools, wants_image);
    own request = OaResponsesRequest {
        model: c.model,
        input: own items,
        store: c.store,
        stream: if (stream) { true } else { null },
        temperature: c.temperature,
        top_p: c.top_p,
        max_output_tokens: c.max_output_tokens,
        reasoning: _reasoning(c),
        text: _text(c, structured),
        parallel_tool_calls: c.parallel_tool_calls,
        tools: own tools,
        tool_choice: own tool_choice,
    };
    // typed request -> json -> drop unset optionals -> put the open-ended JSON
    // back (tool schemas, the output type's schema, then the cache breakpoints
    // that ride on a content part) -> user passthrough LAST.
    own pruned = _restore_format_schema(
        _restore_tool_schemas(_prune_nulls(baml.json.from(request)), request.tools),
        structured,
    );
    own body = ai.wire.merge_request_body(
        _apply_cache_breakpoints(own pruned, breakpoints),
        c.request_body,
    );
    baml.http.Request {
        method: "POST",
        url: _url(c),
        headers: _headers(c, preview = preview),
        body: baml.json.stringify(body),
    }
}

function _image_mime(output_format: string?) -> string {
    own format = (output_format ?? "").trim().to_lower_case();
    match (format) {
        "jpeg" | "jpg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "image/png",
    }
}

function _error_failure(err: OaErrorBody) -> ai.errors.ProviderError {
    ai.errors.ProviderError {
        provider: "openai",
        message: err.message ?? "the OpenAI Responses request failed",
        error_type: err.type,
        error_code: err.code,
        raw_body: baml.json.stringify(err),
        status_code: null,
    }
}

function _response_failure(resp: OaResponse) -> ai.errors.Failure {
    match (resp.error) {
        borrow err: OaErrorBody => _error_failure(err),
        null => {
            _error_failure(OaErrorBody {
                code: null,
                message: `the response ended with status ${resp.status ?? "failed"}`,
            })
        },
    }
}

function parse(resp: OaResponse) -> ai.ModelTurn {
    // A 200 whose response object failed (background mode, and every
    // `response.failed` stream event) is an error, not an empty turn.
    if ((resp.status ?? "") == "failed" || resp.error != null) {
        throw _response_failure(resp);
    }
    own content: ai.content.ModelBlock[] = [];
    own has_call = false;
    own refused = false;
    if borrow output: OaOutputItem[] = resp.output {
        for (borrow item in output) {
            match (item.type) {
                "function_call" => {
                    has_call = true;
                    own args: map<string, unknown> = {};
                    if own s: string = item.arguments {
                        // Provider-malformed output, not a bug in the caller's code:
                        // the raw baml baml.json.ParseError would escape as an untyped
                        // UnknownError, so it is classified like every other
                        // undecodable provider payload (ai.wire.send_as does the
                        // same for the response body).
                        args = baml.json.decode<map<string, unknown>>(s) catch_all (e) {
                            _ => throw ai.errors.ParseFailed {
                                provider: "openai",
                                raw_output: s,
                            },
                        };
                    };
                    content.push(ai.content.ToolUse {
                        id: item.call_id ?? "",
                        name: item.name ?? "",
                        args: own args,
                    });
                    null
                },
                "message" => {
                    if borrow parts: OaContentPart[] = item.content {
                        for (borrow part in parts) {
                            own kind = part.type ?? "";
                            match (kind) {
                                "output_text" => {
                                    content.push(ai.content.Text {
                                        text: part.text ?? "",
                                    });
                                    null
                                },
                                "refusal" => {
                                    refused = true;
                                    content.push(ai.content.Text {
                                        text: part.refusal ?? "",
                                    });
                                    null
                                },
                                _ => null,
                            };
                        }
                    }
                    null
                },
                "reasoning" => {
                    if borrow parts: OaContentPart[] = item.summary {
                        for (borrow part in parts) {
                            if own txt: string = part.text {
                                content.push(ai.content.Reasoning { summary: txt });
                                null
                            } else {
                                null
                            };
                        }
                    }
                    null
                },
                "image_generation_call" => {
                    // The provider-side image tool already ran: its result is turn
                    // content, NOT a tool call the runner has to execute.
                    if own encoded: string = item.result {
                        own mime = _image_mime(item.output_format);
                        content.push(ai.content.Media.new(
                            baml.media.Image.from_base64(encoded, mime),
                            provider_id = item.id,
                            revised_prompt = item.revised_prompt,
                        ));
                        null
                    } else {
                        null
                    };
                    null
                },
                _ => null,
            };
        }
    }
    own stop = if (has_call) {
        ai.content.StopReason.ToolUse
    } else if (refused) {
        ai.content.StopReason.Refused
    } else if ((resp.status ?? "") == "incomplete") {
        if ((resp.incomplete_details?.reason ?? "") == "content_filter") {
            ai.content.StopReason.Refused
        } else {
            ai.content.StopReason.MaxTokens
        }
    } else {
        ai.content.StopReason.Complete
    };
    ai.ModelTurn {
        calls: [],
        child_turns: [],
        content: own content,
        stop_reason: stop,
    }
}

function usage(resp: OaResponse) -> ai.events.Usage? {
    if borrow u: OaUsage = resp.usage {
        ai.events.Usage {
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
            cached_input_tokens: u.input_tokens_details?.cached_tokens,
            reasoning_tokens: u.output_tokens_details?.reasoning_tokens,
            cache_write_input_tokens: u.input_tokens_details?.cache_write_tokens,
            // input_tokens counts the cached share and the cache writes too.
            uncached_input_tokens: ai.internal.uncached_input_tokens(
                u.input_tokens,
                u.input_tokens_details?.cached_tokens,
                cache_write = u.input_tokens_details?.cache_write_tokens,
            ),
        }
    } else {
        null
    }
}

function _accepts_any_text(t: reflect.Type) -> bool {
    own text = string.type();
    if (t == text) {
        return true;
    }
    if own union: reflect.Union = t.as_union() {
        return union.member_types().some((member) -> { member == text });
    }
    false
}

function _parse_output(output_type: reflect.Type, text: string) -> ai.ParsedOutput? {
    if (text.trim().is_empty()) {
        return null;
    }
    own value = sap.parse_type(output_type, text) catch_all (e) {
        _ => {
            return null;
        },
    };
    ai.ParsedOutput { value: own value }
}

/// The output that a `commentary` message holds, or null.
///
/// Models from gpt-5.3-codex on can answer in several messages, labeled by
/// `phase`: `commentary` messages for the model's next step, then a
/// `final_answer`. When the output is prompted as text and the response makes
/// no native tool call, the model writes that step as the commentary (for
/// example the tool calls of a prompted action schema), then writes the
/// `final_answer` as if the step had already run. So the first commentary
/// message that parses into the output type is the turn's output: the runner
/// takes it and does not parse the final answer.
///
/// Null for a text-shaped output type: any text parses as a string, so a
/// commentary preamble would replace the answer.
function _commentary_output(resp: OaResponse, output_type: reflect.Type) -> ai.ParsedOutput? {
    if (_accepts_any_text(output_type)) {
        return null;
    }
    borrow output: OaOutputItem[] = resp.output else {
        return null;
    };
    if (output.some((item) -> { item.type == "function_call" })) {
        return null;
    }
    for (borrow item in output) {
        if (item.type == "message" && item.phase == "commentary") {
            own text = "";
            if borrow parts: OaContentPart[] = item.content {
                for (borrow part in parts) {
                    if ((part.type ?? "") == "output_text") {
                        text = `${text}${part.text ?? ""}`;
                    }
                }
            }
            if own parsed: ai.ParsedOutput = _parse_output(output_type, text) {
                return parsed;
            }
        }
    }
    null
}

function invoke(c: root.ResponsesClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    own structured = _structured_output(c, input);
    own req = ai.LlmTimeoutOptions._resolve(c.timeout)._apply(
        _request(c, input, structured, false, preview = false),
    );
    own sent = ai.wire.send_as_with_wire<OaResponse>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    own ai.wire.SentAs<OaResponse> { value, call } = sent;
    own turn = parse(value);
    own answered = match (structured) {
        borrow plan: StructuredOutput => with_structured_output(own turn, plan, c.provider()),
        null => {
            ai.ModelTurn {
                ...turn,
                parsed_output: _commentary_output(value, input.output_type),
            }
        },
    };
    ai.internal.with_own_call(
        own answered,
        own call,
        usage(value),
        c.model,
        value.model,
    )
}

class OaStreamEvent {
    type: string?,
    delta: string?,
    text: string?,
    arguments: string?,
    item_id: string?,
    output_index: int?,
    // which content part WITHIN the item — required on the text delta/done
    // events, absent on the function-call ones.
    content_index: int?,
    item: OaOutputItem?,
    response: OaResponse?,
    // a bare `error` event puts the failure at the top level ...
    code: string?,
    message: string?,
    // ... but immediate rejections (e.g. quota exhaustion) arrive as the plain
    // HTTP error envelope `{"error": {...}}` on the SSE data line instead.
    error: OaErrorBody?,
}

class OaStreamState {
    mut model: string?,
    mut text_started: map<string, bool>,
    mut call_arguments: map<string, string>,

    function new() -> OaStreamState {
        own started: map<string, bool> = {};
        own buffered: map<string, string> = {};
        OaStreamState {
            model: null,
            text_started: own started,
            call_arguments: own buffered,
        }
    }
}

/// (internal) Which CONTENT PART an event belongs to. `item_id` is the API's own item key
/// (`output_index` is the fallback for events that omit it), and `content_index`
/// distinguishes the parts within one item: a message may carry several text
/// parts, and keying by item alone would let a delta on part 0 suppress the
/// `output_text.done` that is the only delivery of part 1.
function _event_key(event: OaStreamEvent) -> string {
    own item = if own id: string = event.item_id {
        id
    } else if own index: int = event.output_index {
        `#${index}`
    } else {
        ""
    };
    if own part: int = event.content_index {
        `${item}:${part}`
    } else {
        item
    }
}

function _stream_failure(event: OaStreamEvent) -> ai.errors.Failure {
    if borrow response: OaResponse = event.response {
        return _response_failure(response);
    };
    if borrow nested: OaErrorBody = event.error {
        return _error_failure(nested);
    };
    _error_failure(OaErrorBody {
        code: event.code,
        message: event.message,
        type: null,
    })
}

function _stream_events(
    event: OaStreamEvent,
    sse_name: string?,
    mut state: OaStreamState,
) -> ai.stream.Event[] {
    own out: ai.stream.Event[] = [];
    own kind = event.type ?? sse_name ?? "";
    // A top-level `error` envelope only ever appears on failures; surface it
    // even when the rejection line carries no recognizable event type.
    if (kind != "response.failed" && kind != "error") {
        if borrow nested: OaErrorBody = event.error {
            throw _error_failure(nested);
        };
    };
    match (kind) {
        "response.created" | "response.in_progress" => {
            // The resolved model id arrives here. ai.stream.TurnMeta has no
            // model field yet, so it is remembered rather than emitted.
            if borrow started: OaResponse = event.response {
                state.model = started.model;
            };
            null
        },
        "response.output_text.delta" => {
            if own delta: string = event.delta {
                own _ = state.text_started.set(_event_key(event), true);
                out.push(ai.stream.TextDelta { text: delta });
            };
            null
        },
        "response.output_text.done" => {
            // The full text of the item. Emitted only when no delta arrived for
            // it, so a server that sends both does not duplicate the text.
            own key = _event_key(event);
            if (!(state.text_started.get(key) ?? false)) {
                if own full: string = event.text {
                    own _ = state.text_started.set(key, true);
                    out.push(ai.stream.TextDelta { text: full });
                };
                null
            } else {
                null
            };
            null
        },
        "response.function_call_arguments.delta" => {
            if own delta: string = event.delta {
                own key = _event_key(event);
                own _ =
                    state.call_arguments.set(key, (state.call_arguments.get(key) ?? "") + delta);
                if (delta != "") {
                    out.push(ai.stream.ContentSeen {});
                }
            };
            null
        },
        "response.reasoning_summary_text.delta"
        | "response.reasoning_text.delta"
        | "response.refusal.delta" => {
            if ((event.delta ?? "") != "") {
                out.push(ai.stream.ContentSeen {});
            }
            null
        },
        "response.function_call_arguments.done" => {
            if own full: string = event.arguments {
                own _ = state.call_arguments.set(_event_key(event), full);
            };
            null
        },
        "response.failed" | "error" => throw _stream_failure(event),
        "response.completed" | "response.incomplete" => {
            if borrow final_response: OaResponse = event.response {
                own turn = parse(final_response);
                out.push(ai.stream.TurnMeta {
                    stop_reason: turn.stop_reason,
                    usage: usage(final_response),
                    resolved_model: final_response.model,
                });
            };
            out.push(ai.stream.TurnDone {});
            null
        },
        _ => null,
    };
    out
}

function _decode_batch(batch: string, mut state: OaStreamState) -> ai.stream.Event[] {
    own out: ai.stream.Event[] = [];
    for (borrow raw in ai.stream.decode_sse_batch(batch)) {
        if own data: string = raw.data {
            if (data.trim() == "" || data.trim() == "[DONE]") {
                continue;
            }
            own decoded = baml.json.decode<OaStreamEvent>(data) catch_all (e) {
                borrow parse => {
                    throw ai.errors.InvalidResponse {
                        provider: "openai",
                        message: parse.to_string(),
                        raw_body: data,
                        status_code: null,
                    };
                },
            };
            if borrow event: OaStreamEvent = decoded {
                for (own e in _stream_events(event, raw.event, mut state)) {
                    out.push(own e);
                }
            };
            null
        };
    }
    out
}

/// (internal) The failure for a `baml.http.send_sse` that could not open the
/// stream: timeouts, cancellation and a rejected argument keep their type, and
/// only transport errors enter the provider failure taxonomy.
function _stream_open_failure(
    own error: baml.errors.Io
        | baml.errors.Timeout
        | baml.errors.InvalidArgument
        | baml.panics.Cancelled,
) -> never {
    match (own error) {
        own timeout: baml.errors.Timeout => throw timeout,
        own cancelled: baml.panics.Cancelled => throw cancelled,
        borrow io: baml.errors.Io => throw ai.wire.sse_failure("openai", io),
        own invalid: baml.errors.InvalidArgument => throw invalid,
    }
}

function invoke_stream(c: root.ResponsesClient, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
    if (c.structured_output) {
        throw _reject(
            c.provider(),
            "structured outputs do not stream yet; call the function without streaming, or use a client without structured_output",
        );
    }
    own limits = ai.LlmTimeoutOptions._resolve(c.timeout);
    own req = limits._apply(_request(c, input, null, true, preview = false));
    own started = baml.time.Instant.now();
    own sse = baml.http.send_sse(req) catch_all (e) {
        _ => _stream_open_failure(own e),
    };
    own sse_status = sse.status_code;
    own sse_headers = sse.headers.clone();
    own state = baml.sync.Mutex.new(OaStreamState.new());
    // The Responses protocol always ends a live turn with an explicit terminal
    // event (`response.completed` / `response.incomplete` / `response.failed`),
    // so a connection that closes without one is a TRUNCATED turn, never a
    // complete one — opt into ai.stream's strict termination contract so the
    // partial text is reported as ai.errors.NetworkFailure instead of being
    // handed back as a successful answer.
    own stream = ai.stream.TurnStream.from_sse(
        own sse,
        (batch: string) -> |own state| {
            state.with((mut s) -> {
                _decode_batch(batch, mut s) catch_all (e) {
                    _ => throw ai.errors.normalize(own e),
                }
            })
        },
        require_terminal = "openai",
        timeout_options = limits,
        dispatched = started,
    );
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
