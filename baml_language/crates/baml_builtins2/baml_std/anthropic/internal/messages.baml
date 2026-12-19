function _reject(detail: string) -> ai.errors.InvalidRequest {
    ai.errors.InvalidRequest {
        provider: "anthropic",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

class AnthSource {
    type: string,
    media_type: string?,
    data: string?,
    url: string?,
}

class AnthTextBlock {
    type: string,
    text: string,
    cache_control: baml.json.json?,
}

class AnthMediaBlock {
    type: string,
    source: AnthSource,
    cache_control: baml.json.json?,
}

class AnthToolUseBlock {
    type: string,
    id: string,
    name: string,
    input: baml.json.json,
    cache_control: baml.json.json?,
}

class AnthToolResultBlock {
    type: string,
    tool_use_id: string,
    content: string | AnthBlock[],
    is_error: bool,
    cache_control: baml.json.json?,
}

type AnthBlock = AnthTextBlock | AnthMediaBlock | AnthToolUseBlock | AnthToolResultBlock;

class AnthMessageParam {
    role: string,
    content: AnthBlock[],
}

class AnthToolParam {
    name: string,
    description: string,
    input_schema: baml.json.json,
    cache_control: baml.json.json?,
}

class AnthToolChoiceParam {
    type: string,
    name: string?,
    disable_parallel_tool_use: bool?,
}

class AnthThinkingParam {
    type: string,
    budget_tokens: int?,
}

class MessagesRequest {
    model: string,
    max_tokens: int,
    system: AnthBlock[]?,
    messages: AnthMessageParam[],
    tools: AnthToolParam[]?,
    tool_choice: AnthToolChoiceParam?,
    temperature: float?,
    top_p: float?,
    top_k: int?,
    stop_sequences: string[]?,
    thinking: AnthThinkingParam?,
    stream: bool?,
}

class ContentBlock {
    type: string,
    text: string?,
    thinking: string?,
    signature: string?,
    id: string?,
    name: string?,
    input: map<string, unknown>?,
}

class AnthOutputTokensDetails {
    thinking_tokens: int?,
}

class Usage {
    input_tokens: int?,
    output_tokens: int?,
    output_tokens_details: AnthOutputTokensDetails?,
    cache_read_input_tokens: int?,
    cache_creation_input_tokens: int?,
}

class Response {
    id: string?,
    type: string?,
    role: string?,
    model: string?,
    content: ContentBlock[],
    stop_reason: string?,
    stop_sequence: string?,
    usage: Usage?,
}

function _anth_verbatim_subtree(key: string) -> bool {
    key == "input" || key == "input_schema" || key == "cache_control"
}

function _anth_drop_nulls(j: baml.json.json) -> baml.json.json {
    match (j) {
        let obj: map<string, baml.json.json> => {
            let out: map<string, baml.json.json> = {};
            for (let (let key, let value) in obj.entries()) {
                match (value) {
                    null => null,
                    _ => {
                        let kept = if (_anth_verbatim_subtree(key)) {
                            value
                        } else {
                            _anth_drop_nulls(value)
                        };
                        let _ = out.set(key, kept);
                        null
                    },
                };
            }
            out
        },
        let arr: baml.json.json[] => {
            let out: baml.json.json[] = [];
            for (let element in arr) {
                out.push(_anth_drop_nulls(element));
            }
            out
        },
        _ => j,
    }
}

class Message {
    role: string,
    tool_results: bool,
    blocks: AnthBlock[],
}

class Prompt {
    system: AnthBlock[],
    messages: Message[],
}

function _anth_apply_cache_control(blocks: AnthBlock[], cache_control: baml.json.json?) -> void {
    match (cache_control) {
        null => null,
        _ => {
            if let last: AnthBlock = blocks.at(blocks.length() - 1) {
                match (last) {
                    let text: AnthTextBlock => {
                        text.cache_control = cache_control;
                    },
                    let media: AnthMediaBlock => {
                        media.cache_control = cache_control;
                    },
                    let use: AnthToolUseBlock => {
                        use.cache_control = cache_control;
                    },
                    let result: AnthToolResultBlock => {
                        result.cache_control = cache_control;
                    },
                };
            }
        },
    };
}

function _anth_supported_image_mime(mime: string) -> bool {
    let m = mime.to_lower_case();
    m == "image/jpeg" || m == "image/png" || m == "image/gif" || m == "image/webp"
}

function _media_block(
    media: ai.MediaPart,
    block_type: string,
    preview: bool = false,
) -> AnthMediaBlock {
    let resolved = if (preview) {
        ai.wire.resolve_media_preview(media)
    } else {
        ai.wire.resolve_media(media, false)
    };
    let source = if let url: string = resolved.url {
        AnthSource {
            type: "url",
            media_type: null,
            data: null,
            url: url,
        }
    } else {
        if (block_type == "image" && !_anth_supported_image_mime(resolved.mime_type)) {
            throw _reject(
                `Anthropic does not accept ${resolved.mime_type} images: the Messages API supports image/jpeg, image/png, image/gif and image/webp`,
            );
        }
        AnthSource {
            type: "base64",
            media_type: resolved.mime_type,
            data: resolved.base64 ?? "",
            url: null,
        }
    };
    AnthMediaBlock {
        type: block_type,
        source: source,
        cache_control: null,
    }
}

function _lower_block(
    block: ai.content.Block,
    position: string,
    preview: bool = false,
) -> AnthBlock? {
    match (block) {
        let text: ai.content.Text => {
            if (text.text.trim() == "") {
                null
            } else {
                AnthTextBlock {
                    type: "text",
                    text: text.text,
                    cache_control: null,
                }
            }
        },
        let media: ai.content.Media => {
            let block_type = match (media.kind()) {
                "image" => "image",
                "pdf" => "document",
                "audio" => {
                    throw _reject(
                        "Anthropic does not support audio prompt input: the Messages API has no audio content block",
                    );
                },
                _ => {
                    throw _reject(`Anthropic does not support ${media.kind()} prompt input`);
                },
            };
            if (position != "user" && position != "tool_result") {
                throw _reject(
                    `Anthropic only supports ${media.kind()} input in user messages, found ${position}`,
                );
            }
            _media_block(media.media, block_type, preview = preview)
        },
    }
}

function _lower_blocks(
    blocks: ai.content.Block[],
    position: string,
    preview: bool = false,
) -> AnthBlock[] {
    let out: AnthBlock[] = [];
    for (let block in blocks) {
        if let lowered: AnthBlock = _lower_block(block, position, preview = preview) {
            out.push(lowered);
        }
    }
    out
}

function _prompt_blocks(
    message: ai.PromptMessage,
    position: string,
    default_cache_args: baml.json.json,
    preview: bool = false,
) -> AnthBlock[] {
    let blocks: AnthBlock[] = [];
    for (let part in ai.wire.prompt_parts(message, default_cache_args = default_cache_args)) {
        match (part) {
            let text: string => {
                let block = ai.content.Text { text: text };
                if let lowered: AnthBlock = _lower_block(block, position, preview = preview) {
                    blocks.push(lowered);
                }
                null
            },
            let delimiter: ai.CacheDelimiter => {
                _anth_apply_cache_control(blocks, delimiter.args);
                null
            },
            let media: ai.MediaPart => {
                let block = ai.content.Media {
                    media: media,
                    provider_id: null,
                    revised_prompt: null,
                };
                if let lowered: AnthBlock = _lower_block(block, position, preview = preview) {
                    blocks.push(lowered);
                }
                null
            },
        };
    }
    blocks
}

function _lower_prompt(
    prompt: ai.Prompt,
    default_cache_args: baml.json.json,
    preview: bool = false,
) -> Prompt {
    let system: AnthBlock[] = [];
    let messages: Message[] = [];
    for (let message in prompt.messages()) {
        if (message.role == "system") {
            let blocks = _prompt_blocks(message, "system", default_cache_args, preview = preview);
            for (let block in blocks) {
                system.push(block);
            }
            null
        } else {
            let role = if (message.role == "assistant") {
                "assistant"
            } else {
                "user"
            };
            let blocks = _prompt_blocks(message, role, default_cache_args, preview = preview);
            if (blocks.length() > 0) {
                messages.push(Message {
                    role: role,
                    tool_results: false,
                    blocks: blocks,
                });
            }
            null
        };
    }
    Prompt {
        system: system,
        messages: messages,
    }
}

function _tool_result_content(blocks: AnthBlock[]) -> string | AnthBlock[] {
    if (blocks.length() == 0) {
        return "";
    }
    if (blocks.length() == 1) {
        if let text: AnthTextBlock = blocks.at(0) {
            return text.text;
        }
    }
    blocks
}

function _push_tool_result(
    msgs: Message[],
    id: string,
    content: string | AnthBlock[],
    is_error: bool,
) -> void {
    let block = AnthToolResultBlock {
        type: "tool_result",
        tool_use_id: id,
        content: content,
        is_error: is_error,
        cache_control: null,
    };
    if let m: Message = msgs.at(msgs.length() - 1) {
        if (m.tool_results) {
            m.blocks.push(block);
        } else {
            msgs.push(Message {
                role: "user",
                tool_results: true,
                blocks: [block],
            });
        }
    } else {
        msgs.push(Message {
            role: "user",
            tool_results: true,
            blocks: [block],
        });
    }
}

function _lower_journal(j: ai.Journal, preview: bool = false) -> Message[] {
    let msgs: Message[] = [];
    for (let e in j.entries()) {
        match (e) {
            let m: ai.events.UserMessage => {
                let blocks = _lower_blocks(m.content, "user", preview = preview);
                if (blocks.length() > 0) {
                    msgs.push(Message {
                        role: "user",
                        tool_results: false,
                        blocks: blocks,
                    });
                }
                null
            },
            let m: ai.events.AssistantMessage => {
                let blocks: AnthBlock[] = [];
                for (let b in m.content) {
                    match (b) {
                        let content: ai.content.Block => {
                            if let lowered: AnthBlock = _lower_block(
                                content,
                                "assistant",
                                preview = preview,
                            ) {
                                blocks.push(lowered);
                            }
                            null
                        },
                        let u: ai.content.ToolUse => {
                            blocks.push(AnthToolUseBlock {
                                type: "tool_use",
                                id: u.id,
                                name: u.name,
                                input: baml.json.from(u.args),
                                cache_control: null,
                            });
                            null
                        },
                        let r: ai.content.Reasoning => null,
                    };
                }
                if (blocks.length() > 0) {
                    msgs.push(Message {
                        role: "assistant",
                        tool_results: false,
                        blocks: blocks,
                    });
                }
                null
            },
            let c: ai.events.ToolCompleted => {
                _push_tool_result(
                    msgs,
                    c.id,
                    _tool_result_content(
                        _lower_blocks(c.content, "tool_result", preview = preview),
                    ),
                    false,
                );
            },
            let f: ai.events.ToolFailed => {
                _push_tool_result(msgs, f.id, f.message, true);
            },
            _ => null,
        };
    }
    msgs
}

function _render_messages(msgs: Message[]) -> AnthMessageParam[] {
    let out: AnthMessageParam[] = [];
    for (let m in msgs) {
        if let last: AnthMessageParam = out.at(out.length() - 1) {
            if (last.role == m.role) {
                for (let block in m.blocks) {
                    last.content.push(block);
                }
                continue;
            }
        }
        out.push(AnthMessageParam {
            role: m.role,
            content: m.blocks.concat([]),
        });
    }
    out
}

class BodyParams {
    model: string,
    max_tokens: int,
    temperature: float?,
    top_p: float?,
    top_k: int?,
    stop_sequences: string[]?,
    thinking: root.ThinkingConfig?,
    tool_choice: root.ToolChoice?,
    request_body: baml.json.json?,
    provider: string,
    default_cache_args: baml.json.json,
}

function default_cache_control() -> baml.json.json throws never {
    { "type": "ephemeral" }
}

function _body_params(c: root.Client) -> BodyParams {
    BodyParams {
        model: c.model,
        max_tokens: c.max_tokens,
        temperature: c.temperature,
        top_p: c.top_p,
        top_k: c.top_k,
        stop_sequences: c.stop_sequences,
        thinking: c.thinking,
        tool_choice: c.tool_choice,
        request_body: c.request_body,
        provider: "anthropic",
        default_cache_args: c.default_cache_args(),
    }
}

function _tool_params(toolbox: ai.tools.Toolbox) -> AnthToolParam[] {
    let out: AnthToolParam[] = [];
    for (let t in toolbox.list()) {
        out.push(AnthToolParam {
            name: t.name,
            description: t.description,
            input_schema: baml.json.from(t.input_schema),
            cache_control: null,
        });
    }
    out
}

function _tool_choice_param(choice: root.ToolChoice?) -> AnthToolChoiceParam {
    match (choice) {
        null => AnthToolChoiceParam {
            type: "auto",
            name: null,
            disable_parallel_tool_use: null,
        },
        let c: root.ToolChoice => {
            AnthToolChoiceParam {
                type: c.type,
                name: c.name,
                disable_parallel_tool_use: c.disable_parallel_tool_use,
            }
        },
    }
}

function _thinking_param(thinking: root.ThinkingConfig?) -> AnthThinkingParam? {
    match (thinking) {
        null => null,
        let t: root.ThinkingConfig => {
            AnthThinkingParam {
                type: t.type,
                budget_tokens: t.budget_tokens,
            }
        },
    }
}

function messages_request(
    params: BodyParams,
    input: ai.ModelTurnInput,
    stream: bool,
    preview: bool = false,
) -> MessagesRequest {
    let prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    let lowered_prompt = _lower_prompt(prompt, params.default_cache_args, preview = preview);
    let system = lowered_prompt.system;
    let lowered = lowered_prompt.messages;
    for (
        let message in _lower_journal(
            ai.wire.sanitize_for_client(input.journal, params.provider, params.model),
            preview = preview,
        )
    ) {
        lowered.push(message);
    }

    let first_role = lowered.at(0)?.role ?? "";
    let promote_system = first_role != "user" && system.length() > 0;
    let synthesize_user = lowered.length() > 0 && first_role != "user" && system.length() == 0;
    let ordered: Message[] = if (promote_system) {
        [
            Message {
                role: "user",
                tool_results: false,
                blocks: system,
            },
        ]
        .concat(lowered)
    } else if (synthesize_user) {
        [
            Message {
                role: "user",
                tool_results: false,
                blocks: [
                    AnthTextBlock {
                        type: "text",
                        text: "(continue)",
                        cache_control: null,
                    },
                ],
            },
        ]
        .concat(lowered)
    } else {
        lowered
    };
    let messages = _render_messages(ordered);
    if (messages.length() == 0) {
        throw ai.errors.InvalidRequest {
            provider: "anthropic",
            status_code: null,
            detail: "the rendered prompt and journal produced no message content",
            raw_body: null,
        };
    }

    let system_param: AnthBlock[]? = if (promote_system || system.length() == 0) {
        null
    } else {
        system
    };
    let has_tools = !input.toolbox.is_empty();
    let tool_params: AnthToolParam[]? = if (has_tools) {
        _tool_params(input.toolbox)
    } else {
        null
    };
    let choice: AnthToolChoiceParam? = if (has_tools) {
        _tool_choice_param(params.tool_choice)
    } else {
        null
    };
    let stream_flag: bool? = if (stream) { true } else { null };
    MessagesRequest {
        model: params.model,
        max_tokens: params.max_tokens,
        system: system_param,
        messages: messages,
        tools: tool_params,
        tool_choice: choice,
        temperature: params.temperature,
        top_p: params.top_p,
        top_k: params.top_k,
        stop_sequences: params.stop_sequences,
        thinking: _thinking_param(params.thinking),
        stream: stream_flag,
    }
}

function messages_body(
    params: BodyParams,
    input: ai.ModelTurnInput,
    stream: bool,
    preview: bool = false,
) -> string {
    let request = messages_request(params, input, stream, preview = preview);
    let base = _anth_drop_nulls(baml.json.from(request));
    baml.json.stringify(ai.wire.merge_request_body(base, params.request_body))
}

function _query_suffix(query_params: map<string, string>?) -> string {
    match (query_params) {
        null => "",
        let params: map<string, string> => {
            let pairs: string[] = [];
            for (let (let key, let entry_value) in params.entries()) {
                pairs.push(`${key}=${entry_value}`);
            }
            if (pairs.length() > 0) {
                `?${pairs.join("&")}`
            } else {
                ""
            }
        },
    }
}

function _headers(c: root.Client, preview: bool = false) -> map<string, string> {
    let headers: map<string, string> = {
        "anthropic-version": "2023-06-01",
        "content-type": "application/json",
    };
    if let extra: map<string, string> = c.headers {
        for (let (let key, let entry_value) in extra.entries()) {
            let _ = headers.set(key.to_lower_case(), entry_value);
        }
    }
    if (!preview) {
        let _ = headers.set("x-api-key", c.resolved_api_key());
    }
    headers
}

function _request(
    c: root.Client,
    input: ai.ModelTurnInput,
    stream: bool,
    preview: bool = false,
) -> baml.http.Request {
    let base = c.resolved_base_url() ?? "https://api.anthropic.com";
    baml.http.Request {
        method: "POST",
        url: `${base}/v1/messages${_query_suffix(c.query_params)}`,
        headers: _headers(c, preview = preview),
        body: messages_body(_body_params(c), input, stream, preview = preview),
    }
}

function render(c: root.Client, input: ai.ModelTurnInput) -> baml.http.Request {
    _request(c, input, false, preview = false)
}

function preview(c: root.Client, input: ai.ModelTurnInput) -> baml.http.Request {
    _request(c, input, false, preview = true)
}

function _stop_reason(s: string) -> ai.content.StopReason {
    match (s) {
        "end_turn" | "stop_sequence" => ai.content.StopReason.Complete,
        "tool_use" => ai.content.StopReason.ToolUse,
        "refusal" => ai.content.StopReason.Refused,
        _ => ai.content.StopReason.MaxTokens,
    }
}

function parse(resp: Response) -> ai.ModelTurn {
    let content: ai.content.ModelBlock[] = [];
    for (let b in resp.content) {
        match (b.type) {
            "text" => {
                content.push(ai.content.Text { text: b.text ?? "" });
                null
            },
            "thinking" => {
                content.push(ai.content.Reasoning {
                    summary: b.thinking ?? "",
                });
                null
            },
            "tool_use" => {
                let empty_args: map<string, unknown> = {};
                content.push(ai.content.ToolUse {
                    id: b.id ?? "",
                    name: b.name ?? "",
                    args: b.input ?? empty_args,
                });
                null
            },
            _ => null,
        };
    }

    let stop = match (resp.stop_reason) {
        null => ai.content.StopReason.Complete,
        let s: string => _stop_reason(s),
    };

    ai.ModelTurn {
        calls: [],
        child_turns: [],
        content: content,
        stop_reason: stop,
    }
}

function usage(resp: Response) -> ai.events.Usage? {
    match (resp.usage) {
        let u: Usage => {
            _events_usage(
                u.input_tokens,
                u.output_tokens,
                u.cache_read_input_tokens,
                u.cache_creation_input_tokens,
                u.output_tokens_details?.thinking_tokens,
            )
        },
        null => null,
    }
}

function _events_usage(
    input: int?,
    output: int?,
    cache_read: int?,
    cache_creation: int?,
    thinking: int?,
) -> ai.events.Usage {
    ai.events.Usage {
        input_tokens: ai.internal.total_input_tokens(input, cache_read, cache_creation),
        output_tokens: output,
        cached_input_tokens: cache_read,
        reasoning_tokens: thinking,
        cache_write_input_tokens: cache_creation,
        uncached_input_tokens: input,
    }
}

function invoke(c: root.Client, input: ai.ModelTurnInput) -> ai.ModelTurn {
    let req =
        ai.LlmTimeoutOptions._resolve(c.timeout)._apply(_request(c, input, false, preview = false));
    let sent = ai.wire.send_as_with_wire<Response>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    ai.internal.with_own_call(
        parse(sent.value),
        sent.call,
        usage(sent.value),
        c.model,
        sent.value.model,
    )
}

class AnthStreamUsage {
    input_tokens: int?,
    output_tokens: int?,
    cache_read_input_tokens: int?,
    cache_creation_input_tokens: int?,
    output_tokens_details: AnthOutputTokensDetails?,
}

function _anth_stream_meta(
    stop: ai.content.StopReason?,
    usage: AnthStreamUsage?,
    resolved_model: string? = null,
) -> ai.stream.TurnMeta {
    ai.stream.TurnMeta {
        stop_reason: stop,
        resolved_model: resolved_model,
        usage: match (usage) {
            let u: AnthStreamUsage => {
                _events_usage(
                    u.input_tokens,
                    u.output_tokens,
                    u.cache_read_input_tokens,
                    u.cache_creation_input_tokens,
                    u.output_tokens_details?.thinking_tokens,
                )
            },
            null => null,
        },
    }
}

class AnthStreamDelta {
    type: string?,
    text: string?,
    partial_json: string?,
    thinking: string?,
    signature: string?,
    stop_reason: string?,
    stop_sequence: string?,
}

class AnthStreamContentBlock {
    type: string?,
    id: string?,
    name: string?,
    text: string?,
    thinking: string?,
}

class AnthStreamMessage {
    id: string?,
    model: string?,
    stop_reason: string?,
    usage: AnthStreamUsage?,
}

class AnthStreamError {
    type: string?,
    message: string?,
}

class AnthStreamEvent {
    type: string?,
    index: int?,
    delta: AnthStreamDelta?,
    content_block: AnthStreamContentBlock?,
    message: AnthStreamMessage?,
    usage: AnthStreamUsage?,
    error: AnthStreamError?,
}

class AnthStreamToolCall {
    index: int,
    id: string,
    name: string,
    args_json: string,
}

class AnthStreamState {
    thinking: string,
    signature: string,
    tool_calls: AnthStreamToolCall[],
    stop_reason_raw: string?,
    model: string?,

    function new() -> AnthStreamState {
        AnthStreamState {
            thinking: "",
            signature: "",
            tool_calls: [],
            stop_reason_raw: null,
            model: null,
        }
    }

    function tool_uses(self) -> ai.content.ToolUse[] {
        let out: ai.content.ToolUse[] = [];
        for (let call in self.tool_calls) {
            let empty: map<string, unknown> = {};
            let args = if (call.args_json.trim() == "") {
                empty
            } else {
                baml.json.decode<map<string, unknown>>(call.args_json) catch_all (e) {
                    _ => empty,
                }
            };
            out.push(ai.content.ToolUse {
                id: call.id,
                name: call.name,
                args: args,
            });
        }
        out
    }
}

function _anth_stream_call_at(state: AnthStreamState, index: int?) -> AnthStreamToolCall? {
    let wanted = index ?? -1;
    for (let call in state.tool_calls) {
        if (call.index == wanted) {
            return call;
        }
    }
    null
}

function _anth_stream_failure(error: AnthStreamError?, raw: string) -> ai.errors.Failure {
    if let reported: AnthStreamError = error {
        ai.errors.ProviderError {
            provider: "anthropic",
            message: reported.message ?? reported.type ?? "the Anthropic request failed",
            error_type: reported.type,
            error_code: null,
            raw_body: raw,
            status_code: null,
        }
    } else {
        ai.errors.InvalidResponse {
            provider: "anthropic",
            message: "the error event contained no error object",
            raw_body: raw,
            status_code: null,
        }
    }
}

function decode_batch(batch: string, state: AnthStreamState) -> ai.stream.Event[] {
    let out: ai.stream.Event[] = [];
    for (let raw in ai.stream.decode_sse_batch(batch)) {
        if let data: string = raw.data {
            if (data.trim() == "") {
                continue;
            }
            let ev = baml.json.decode<AnthStreamEvent>(data) catch_all (e) {
                let parse => {
                    throw ai.errors.InvalidResponse {
                        provider: "anthropic",
                        message: parse.to_string(),
                        raw_body: data,
                        status_code: null,
                    };
                },
            };
            if let event: AnthStreamEvent = ev {
                let t = event.type ?? raw.event ?? "";
                match (t) {
                    "error" => {
                        throw _anth_stream_failure(event.error, data);
                    },
                    "message_start" => {
                        if let message: AnthStreamMessage = event.message {
                            state.model = message.model;
                        }
                        out.push(_anth_stream_meta(
                            null,
                            event.message?.usage,
                            resolved_model = event.message?.model,
                        ));
                        null
                    },
                    "content_block_start" => {
                        if let block: AnthStreamContentBlock = event.content_block {
                            let kind = block.type ?? "";
                            match (kind) {
                                "tool_use" => {
                                    state.tool_calls.push(AnthStreamToolCall {
                                        index: event.index ?? state.tool_calls.length(),
                                        id: block.id ?? "",
                                        name: block.name ?? "",
                                        args_json: "",
                                    });
                                    null
                                },
                                "thinking" => {
                                    state.thinking = `${state.thinking}${block.thinking ?? ""}`;
                                    if ((block.thinking ?? "") != "") {
                                        out.push(ai.stream.ContentSeen {});
                                    }
                                    null
                                },
                                _ => {
                                    if let text: string = block.text {
                                        if (text != "") {
                                            out.push(ai.stream.TextDelta { text: text });
                                        }
                                    }
                                    null
                                },
                            };
                            null
                        } else {
                            null
                        };
                        null
                    },
                    "content_block_delta" => {
                        if let d: AnthStreamDelta = event.delta {
                            let kind = d.type ?? "";
                            match (kind) {
                                "text_delta" => {
                                    if let text: string = d.text {
                                        out.push(ai.stream.TextDelta { text: text });
                                    }
                                    null
                                },
                                "input_json_delta" => {
                                    if let call: AnthStreamToolCall = _anth_stream_call_at(
                                        state,
                                        event.index,
                                    ) {
                                        call.args_json = `${call.args_json}${d.partial_json ?? ""}`;
                                    }
                                    if ((d.partial_json ?? "") != "") {
                                        out.push(ai.stream.ContentSeen {});
                                    }
                                    null
                                },
                                "thinking_delta" => {
                                    state.thinking = `${state.thinking}${d.thinking ?? ""}`;
                                    if ((d.thinking ?? "") != "") {
                                        out.push(ai.stream.ContentSeen {});
                                    }
                                    null
                                },
                                "signature_delta" => {
                                    state.signature = `${state.signature}${d.signature ?? ""}`;
                                    null
                                },
                                _ => null,
                            };
                            null
                        } else {
                            null
                        };
                        null
                    },
                    "message_delta" => {
                        let stop: ai.content.StopReason? = match (event.delta?.stop_reason) {
                            null => null,
                            let s: string => {
                                state.stop_reason_raw = s;
                                _stop_reason(s)
                            },
                        };
                        out.push(_anth_stream_meta(stop, event.usage));
                        null
                    },
                    "message_stop" => {
                        out.push(ai.stream.TurnDone {});
                        null
                    },
                    _ => null,
                };
                null
            } else {
                null
            };
            null
        } else {
            null
        };
    }
    out
}

function _stream_open_failure(error: baml.errors.Io | baml.errors.Timeout) -> never {
    match (error) {
        let timeout: baml.errors.Timeout => throw timeout,
        let io: baml.errors.Io => throw ai.wire.sse_failure("anthropic", io),
    }
}

function invoke_stream(c: root.Client, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
    let limits = ai.LlmTimeoutOptions._resolve(c.timeout);
    let req = limits._apply(_request(c, input, true, preview = false));
    let started = baml.time.Instant.now();
    let sse = baml.http.send_sse(req) catch (e) {
        baml.errors.Io => _stream_open_failure(e),
        baml.errors.Timeout => _stream_open_failure(e),
    };
    let state = AnthStreamState.new();
    let stream = ai.stream.TurnStream.from_sse(
        sse,
        (batch: string) -> {
            decode_batch(batch, state) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        },
        require_terminal = "anthropic",
        timeout_options = limits,
        dispatched = started,
    );
    let call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: started,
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
            status: sse.status_code,
            headers: sse.headers,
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
