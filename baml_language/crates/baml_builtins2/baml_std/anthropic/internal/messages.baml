// ---------------------------------------------------------------------------
// Local rejections.

/// (internal) Every LOCAL, pre-send rejection in the Anthropic client throws ONE error
/// identity: `ai.errors.InvalidRequest` with a null status code — the class
/// the Responses, Google, Images and Bedrock clients already use.
///
/// It matters that this is an `ai.errors.Failure` and not
/// `baml.errors.InvalidArgument`: `ai.errors.normalize` flattens a non-Failure
/// into an untyped `baml.errors.UnknownError`, and `ai.Fallback` only advances
/// to the next member on a TYPED failure. A missing key in one member of a
/// fallback chain has to fall through, not abort the chain.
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
    implements baml.Clone {}
}

class AnthTextBlock {
    type: string,
    text: string,
    // Prompt-caching directive: {"type":"ephemeral"}, or with a lifetime
    // {"type":"ephemeral","ttl":"1h"}. Deliberately untyped: it is the `args`
    // of a `${cache(args)}` in the prompt, sent as written.
    mut cache_control: baml.json.json?,
    implements baml.Clone {}
}

class AnthMediaBlock {
    type: string,
    source: AnthSource,
    mut cache_control: baml.json.json?,
    implements baml.Clone {}
}

class AnthToolUseBlock {
    type: string,
    id: string,
    name: string,
    input: baml.json.json,
    mut cache_control: baml.json.json?,
    implements baml.Clone {}
}

class AnthToolResultBlock {
    type: string,
    tool_use_id: string,
    content: string | AnthBlock[],
    is_error: bool,
    mut cache_control: baml.json.json?,
    implements baml.Clone {
        function clone(self) -> Self throws never {
            AnthToolResultBlock {
                type: self.type,
                tool_use_id: self.tool_use_id,
                content: self.content.clone(),
                is_error: self.is_error,
                cache_control: self.cache_control.clone(),
            }
        }
    }
}

type AnthBlock = AnthTextBlock | AnthMediaBlock | AnthToolUseBlock | AnthToolResultBlock;

class AnthMessageParam {
    role: string,
    mut content: AnthBlock[],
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

// ---------------------------------------------------------------------------
// Response envelope. from_string ignores unknown fields; only what the
// client reads is typed, and EVERY field the API may omit is optional
// (a required int here is an InvalidResponse waiting to happen).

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
    // NOTE (cross-provider semantics, accepted): Anthropic's `input_tokens`
    // counts only the tokens AFTER the last cache breakpoint —
    // `total_input_tokens = input_tokens + cache_read_input_tokens +
    // cache_creation_input_tokens` — while `ai.events.Usage.input_tokens`
    // elsewhere (OpenAI) is the full prompt with the cached part as a SUBSET.
    // The provider number is reported verbatim, so a heavily cached prompt
    // reports a small `input_tokens`; normalizing it would need the
    // cache_creation slot `ai.events.Usage` does not have yet (folding cache
    // writes into `cached_input_tokens` would misreport cost — they are billed
    // ABOVE the input rate), so a partial sum here would trade one wrong number
    // for another. Cost accounting must read the cache counters too.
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

/// (internal) Drop null-valued map entries, recursively. BAML serializes an unset optional
/// field as an explicit `null`, which the Messages API rejects for several
/// parameters; the typed request classes above therefore go through this on
/// their way to the wire, which is exactly serde's `skip_serializing_if =
/// "Option::is_none"` in the Rust builders this replaces.
///
/// Nulls INSIDE arrays are preserved (a JSON Schema `"enum": [null]` survives),
/// and the three OPAQUE subtrees below are copied verbatim. The passthrough merge —
/// where `null` means "delete this key" — still runs AFTER this, on the
/// already-pruned base.
///
/// `input` (a replayed tool call's arguments) and `input_schema` (a tool's JSON
/// Schema) are user/model JSON whose keys are DATA, not request parameters: a
/// null there means "the model answered null" / `"default": null`, not "unset
/// option". Pruning them rewrote conversation history on replay — every optional
/// tool parameter the model answered with null silently vanished from the
/// replayed tool_use, and the generated schema types optionals as
/// `["string","null"]` and marks them required, so a null answer is the
/// schema-conformant one.
///
/// `cache_control` is the `args` of a `${cache(args)}` in the prompt, which
/// this client sends as written.
function _anth_verbatim_subtree(key: string) -> bool {
    key == "input" || key == "input_schema" || key == "cache_control"
}

function _anth_drop_nulls(own j: baml.json.json) -> baml.json.json {
    match (own j) {
        own obj: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            for (own (key, value) in obj.entries()) {
                match (value) {
                    null => null,
                    _ => {
                        own kept = if (_anth_verbatim_subtree(key)) {
                            value
                        } else {
                            _anth_drop_nulls(own value)
                        };
                        own _ = out.set(key, own kept);
                        null
                    },
                };
            }
            out
        },
        own arr: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (own element in arr) {
                out.push(_anth_drop_nulls(own element));
            }
            out
        },
        own other => other,
    }
}

class Message {
    role: string,
    tool_results: bool,
    mut blocks: AnthBlock[],
    implements baml.Clone {}
}

class Prompt {
    system: AnthBlock[],
    messages: Message[],
}

/// (internal) Anthropic places a cache breakpoint ON a content block, while a
/// `${cache(args)}` in the prompt sits BETWEEN parts. The breakpoint goes on
/// the last block lowered before the delimiter, so everything up to and
/// including that block is the cached prefix, and `args` is the value of
/// `cache_control`, as written.
///
/// Nothing is set when `blocks` is empty (there is no content before the
/// delimiter in its message) or when `args` is null. A second delimiter with no
/// block in between overwrites the first.
function _anth_apply_cache_control(
    mut blocks: AnthBlock[],
    own cache_control: baml.json.json?,
) -> void {
    match (cache_control) {
        null => null,
        _ => {
            if (blocks.length() > 0) {
                match (borrow mut blocks[blocks.length() - 1]) {
                    borrow mut text: AnthTextBlock => {
                        text.cache_control = cache_control;
                    },
                    borrow mut media: AnthMediaBlock => {
                        media.cache_control = cache_control;
                    },
                    borrow mut use: AnthToolUseBlock => {
                        use.cache_control = cache_control;
                    },
                    borrow mut result: AnthToolResultBlock => {
                        result.cache_control = cache_control;
                    },
                };
            }
        },
    };
}

/// (internal) One media part -> its `{type, source}` block. `resolve_media(_, false)`
/// passes an ordinary http(s) URL straight through as `source.type: "url"`
/// (Anthropic fetches it itself) and inlines everything else as base64 —
/// sys_llm's `send_url` default for this provider.
/// The four image media types the Messages API accepts on a base64 source. It
/// validates the declared `media_type` against the actual bytes, so anything
/// else is a 400 — including `image/svg+xml` (which `baml.media.Image.infer_mime_type`
/// produces for an `.svg` source) and `image/png` guessed for an unknown
/// extension. Checking here keeps the error client-side and specific; the check
/// is per-provider because the allowed set is.
function _anth_supported_image_mime(mime: string) -> bool {
    own m = mime.to_lower_case();
    m == "image/jpeg" || m == "image/png" || m == "image/gif" || m == "image/webp"
}

function _media_block(
    media: ai.MediaPart,
    block_type: string,
    preview: bool = false,
) -> AnthMediaBlock {
    own resolved = if (preview) {
        ai.wire.resolve_media_preview(media)
    } else {
        ai.wire.resolve_media(media, false)
    };
    own source = if own url: string = resolved.url {
        // A URL source carries no media_type: Anthropic fetches and sniffs the
        // bytes itself, so the guessed mime never reaches the wire.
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
        source: own source,
        cache_control: null,
    }
}

/// One content block at `position` -> its wire block, or null when it lowers
/// to nothing. The Messages API's input modalities, per position:
///
///   position    | text   | image  | pdf    | audio  | video
///   system      | Accept | Reject | Reject | Reject | Reject
///   user        | Accept | Accept | Accept | Reject | Reject
///   assistant   | Accept | Reject | Reject | Reject | Reject
///   tool_result | Accept | Accept | Accept | Reject | Reject
///
/// Image and document blocks are user input: they belong in a user message
/// or inside a `tool_result` (whose content is a list of the same blocks).
/// There is no audio or video input block at all, so those are rejected
/// everywhere — an invented `{"type":"input_audio"}` used to guarantee a 400.
function _lower_block(
    block: ai.content.Block,
    position: string,
    preview: bool = false,
) -> AnthBlock? {
    match (block) {
        borrow text: ai.content.Text => {
            // The API rejects empty and whitespace-only text blocks, and a
            // rendered prompt routinely produces them around media parts.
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
        borrow media: ai.content.Media => {
            own block_type = match (media.kind()) {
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
    own out: AnthBlock[] = [];
    for (borrow block in blocks) {
        if own lowered: AnthBlock = _lower_block(block, position, preview = preview) {
            out.push(own lowered);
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
    own blocks: AnthBlock[] = [];
    for (own part in ai.wire.prompt_parts(message, default_cache_args = default_cache_args)) {
        match (own part) {
            own text: string => {
                own block = ai.content.Text { text: text };
                if own lowered: AnthBlock = _lower_block(block, position, preview = preview) {
                    blocks.push(own lowered);
                }
                null
            },
            own delimiter: ai.CacheDelimiter => {
                _anth_apply_cache_control(mut blocks, delimiter.args.clone());
                null
            },
            own media: ai.MediaPart => {
                own block = ai.content.Media {
                    media: own media,
                    provider_id: null,
                    revised_prompt: null,
                };
                if own lowered: AnthBlock = _lower_block(block, position, preview = preview) {
                    blocks.push(own lowered);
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
    own system: AnthBlock[] = [];
    own messages: Message[] = [];
    for (borrow message in prompt.messages()) {
        if (message.role == "system") {
            own blocks = _prompt_blocks(message, "system", default_cache_args, preview = preview);
            for (own block in blocks) {
                system.push(own block);
            }
            null
        } else {
            own role = if (message.role == "assistant") {
                "assistant"
            } else {
                "user"
            };
            own blocks = _prompt_blocks(message, role, default_cache_args, preview = preview);
            // A message that lowered to nothing (all-whitespace text) is
            // dropped: `content: []` is a 400.
            if (blocks.length() > 0) {
                messages.push(Message {
                    role: role,
                    tool_results: false,
                    blocks: own blocks,
                });
            }
            null
        };
    }
    Prompt {
        system: own system,
        messages: own messages,
    }
}

// ---------------------------------------------------------------------------
// ai.Journal lowering. Anthropic requires strict user/assistant alternation and
// tool_result blocks in a user message immediately after the assistant
// tool_use message, so consecutive tool results group into ONE user message.

function _tool_result_content(own blocks: AnthBlock[]) -> string | AnthBlock[] {
    if (blocks.length() == 0) {
        return "";
    }
    if (blocks.length() == 1) {
        if borrow text: AnthTextBlock = blocks.at(0) {
            return text.text;
        }
    }
    blocks
}

function _push_tool_result(
    mut msgs: Message[],
    id: string,
    own content: string | AnthBlock[],
    is_error: bool,
) -> void {
    own block = AnthToolResultBlock {
        type: "tool_result",
        tool_use_id: id,
        content: own content,
        is_error: is_error,
        cache_control: null,
    };
    if (msgs.length() > 0 && msgs[msgs.length() - 1].tool_results) {
        msgs[msgs.length() - 1].blocks.push(own block);
    } else {
        msgs.push(Message {
            role: "user",
            tool_results: true,
            blocks: [own block],
        });
    }
}

/// (internal) ai.RunStarted/ai.ToolRequested/ai.Usage/ai.FinalProduced are not promptable and skip;
/// skipped events never close an open tool_result group.
function _lower_journal(j: ai.Journal, preview: bool = false) -> Message[] {
    own msgs: Message[] = [];
    for (borrow e in j.entries()) {
        match (e) {
            borrow m: ai.events.UserMessage => {
                own blocks = _lower_blocks(m.content, "user", preview = preview);
                if (blocks.length() > 0) {
                    msgs.push(Message {
                        role: "user",
                        tool_results: false,
                        blocks: own blocks,
                    });
                }
                null
            },
            borrow m: ai.events.AssistantMessage => {
                own blocks: AnthBlock[] = [];
                for (borrow b in m.content) {
                    match (b) {
                        borrow content: ai.content.Block => {
                            if own lowered: AnthBlock = _lower_block(
                                content,
                                "assistant",
                                preview = preview,
                            ) {
                                blocks.push(own lowered);
                            }
                            null
                        },
                        borrow u: ai.content.ToolUse => {
                            blocks.push(AnthToolUseBlock {
                                type: "tool_use",
                                id: u.id,
                                name: u.name,
                                input: baml.json.from(u.args),
                                cache_control: null,
                            });
                            null
                        },
                        // Dropped: replaying thinking without its signature is
                        // rejected by the API, and ai.content.Reasoning has no
                        // signature field. ai.wire.sanitize_for_client already
                        // drops foreign-client reasoning; this drops the rest.
                        borrow r: ai.content.Reasoning => null,
                    };
                }
                // An assistant turn that lowers to nothing is dropped rather
                // than sent as `content: []` (the reasoning-only turn that made
                // the API 400). ai.wire.sanitize_for_client removes most of
                // these upstream; this is the belt to its braces.
                if (blocks.length() > 0) {
                    msgs.push(Message {
                        role: "assistant",
                        tool_results: false,
                        blocks: own blocks,
                    });
                }
                null
            },
            borrow c: ai.events.ToolCompleted => {
                _push_tool_result(
                    mut msgs,
                    c.id,
                    _tool_result_content(
                        _lower_blocks(c.content, "tool_result", preview = preview),
                    ),
                    false,
                );
            },
            borrow f: ai.events.ToolFailed => {
                _push_tool_result(mut msgs, f.id, f.message, true);
            },
            _ => null,
        };
    }
    msgs
}

/// (internal) The API wants user and assistant to alternate, and several paths here can
/// leave two of the same role side by side: a dropped assistant turn (a
/// reasoning-only reply lowers to no blocks) leaves the user turns that
/// bracketed it adjacent, and the rendered prompt can end on the role the
/// journal opens with. The leading-role repair above only fixes an
/// assistant-FIRST list, so a mid-conversation clash reached the wire.
///
/// Concatenating the block lists of same-role neighbours repairs every such
/// shape. Block order is preserved and messages are joined in order, so a
/// `cache_control` marker still sits on exactly the block it was placed on.
/// `_push_tool_result`'s grouping becomes a special case of this.
function _render_messages(msgs: Message[]) -> AnthMessageParam[] {
    own out: AnthMessageParam[] = [];
    for (borrow m in msgs) {
        if (out.length() > 0 && out[out.length() - 1].role == m.role) {
            for (borrow block in m.blocks) {
                out[out.length() - 1].content.push(block.clone());
            }
            continue;
        }
        out.push(AnthMessageParam {
            role: m.role,
            content: m.blocks.clone(),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Body construction, factored away from URL/auth so a Vertex `rawPredict`
// client can reuse it verbatim.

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
        stop_sequences: c.stop_sequences.clone(),
        thinking: c.thinking.clone(),
        tool_choice: c.tool_choice.clone(),
        request_body: c.request_body.clone(),
        provider: "anthropic",
        default_cache_args: c.default_cache_args(),
    }
}

function _tool_params(toolbox: ai.tools.Toolbox) -> AnthToolParam[] {
    own out: AnthToolParam[] = [];
    for (borrow t in toolbox.list()) {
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
        borrow c: root.ToolChoice => {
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
        borrow t: root.ThinkingConfig => {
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
    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    own Prompt { system, messages: own lowered } =
        _lower_prompt(prompt, params.default_cache_args, preview = preview);
    // Sanitize BEFORE lowering: foreign-client reasoning, empty turns and
    // orphaned tool calls are repaired once, in ai.wire, for every provider.
    for (
        own message in _lower_journal(
            ai.wire.sanitize_for_client(input.journal, params.provider, params.model),
            preview = preview,
        )
    ) {
        lowered.push(own message);
    }

    // The API requires a non-empty message list that starts with a user
    // message. Normal role-less prompts already lower to user; these two flags
    // cover the shapes that do not.
    own first_role = lowered.at(0)?.role ?? "";
    // System-only (or assistant-first WITH system content): promote the system
    // blocks into a leading user message — the old first-turn fallback — rather
    // than flattening an otherwise well-formed prompt.
    own promote_system = first_role != "user" && system.length() > 0;
    // Assistant-first with NO system content: there is nothing to promote, so
    // synthesize the leading user turn the API insists on. Without this the
    // request is a guaranteed 400.
    own synthesize_user = lowered.length() > 0 && first_role != "user" && system.length() == 0;
    own ordered: Message[] = if (promote_system) {
        [
            Message {
                role: "user",
                tool_results: false,
                blocks: system.clone(),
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
    own messages = _render_messages(ordered);
    if (messages.length() == 0) {
        throw ai.errors.InvalidRequest {
            provider: "anthropic",
            status_code: null,
            detail: "the rendered prompt and journal produced no message content",
            raw_body: null,
        };
    }

    own system_param: AnthBlock[]? = if (promote_system || system.length() == 0) {
        null
    } else {
        system
    };
    own has_tools = !input.toolbox.is_empty();
    own tool_params: AnthToolParam[]? = if (has_tools) {
        _tool_params(input.toolbox)
    } else {
        null
    };
    own choice: AnthToolChoiceParam? = if (has_tools) {
        _tool_choice_param(params.tool_choice)
    } else {
        null
    };
    own stream_flag: bool? = if (stream) { true } else { null };
    MessagesRequest {
        model: params.model,
        max_tokens: params.max_tokens,
        system: own system_param,
        messages: own messages,
        tools: own tool_params,
        tool_choice: own choice,
        temperature: params.temperature,
        top_p: params.top_p,
        top_k: params.top_k,
        stop_sequences: params.stop_sequences.clone(),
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
    own request = messages_request(params, input, stream, preview = preview);
    own base = _anth_drop_nulls(baml.json.from(request));
    baml.json.stringify(ai.wire.merge_request_body(base, params.request_body))
}

function _query_suffix(query_params: map<string, string>?) -> string {
    match (query_params) {
        null => "",
        borrow params: map<string, string> => {
            own pairs: string[] = [];
            for (own (key, entry_value) in params.entries()) {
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

/// (internal) Defaults, then the caller's headers, then auth. User headers come FIRST so
/// `anthropic-beta` (and `anthropic-dangerous-direct-browser-access`, which the
/// WASM playground needs) are reachable and `anthropic-version` is overridable;
/// `x-api-key` is applied last so a stray header cannot break authentication.
function _headers(c: root.Client, preview: bool = false) -> map<string, string> {
    own headers: map<string, string> = {
        "anthropic-version": "2023-06-01",
        "content-type": "application/json",
    };
    if borrow extra: map<string, string> = c.headers {
        for (own (key, entry_value) in extra.entries()) {
            own _ = headers.set(key.to_lower_case(), entry_value);
        }
    }
    if (!preview) {
        own _ = headers.set("x-api-key", c.resolved_api_key());
    }
    headers
}

function _request(
    c: root.Client,
    input: ai.ModelTurnInput,
    stream: bool,
    preview: bool = false,
) -> baml.http.Request {
    own base = c.resolved_base_url() ?? "https://api.anthropic.com";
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

/// (internal) One wire stop_reason string -> the canonical stop reason.
///
/// `end_turn`/`stop_sequence` are the only reasons that mean "the model said
/// everything it meant to say". `pause_turn`, `model_context_window_exceeded`
/// and anything Anthropic ships next are TRUNCATIONS, so they map to MaxTokens
/// (the runner's "incomplete answer" outcome) rather than silently reporting a
/// truncated candidate as a successful completion.
function _stop_reason(s: string) -> ai.content.StopReason {
    match (s) {
        "end_turn" | "stop_sequence" => ai.content.StopReason.Complete,
        "tool_use" => ai.content.StopReason.ToolUse,
        "refusal" => ai.content.StopReason.Refused,
        _ => ai.content.StopReason.MaxTokens,
    }
}

function parse(resp: Response) -> ai.ModelTurn {
    own content: ai.content.ModelBlock[] = [];
    for (borrow b in resp.content) {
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
                own args: map<string, unknown> = if borrow input: map<string, unknown> = b.input {
                    baml.internal.clone_unknown_map(input)
                } else {
                    {}
                };
                content.push(ai.content.ToolUse {
                    id: b.id ?? "",
                    name: b.name ?? "",
                    args: own args,
                });
                null
            },
            _ => null,
        };
    }

    own stop = match (resp.stop_reason) {
        null => ai.content.StopReason.Complete,
        borrow s: string => _stop_reason(s),
    };

    ai.ModelTurn {
        calls: [],
        child_turns: [],
        content: own content,
        stop_reason: stop,
    }
}

function usage(resp: Response) -> ai.events.Usage? {
    match (resp.usage) {
        borrow u: Usage => {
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
    own req =
        ai.LlmTimeoutOptions._resolve(c.timeout)._apply(_request(c, input, false, preview = false));
    own sent = ai.wire.send_as_with_wire<Response>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    ai.internal.with_own_call(
        parse(sent.value),
        sent.call.clone(),
        usage(sent.value),
        c.model,
        sent.value.model,
    )
}

// ---------------------------------------------------------------------------
// Streaming (Messages API SSE).
//
// Wire events: `message_start` carries `message.usage` (input + cache tokens)
// and the resolved model; `content_block_start` opens a block and names a
// tool_use call; `content_block_delta` carries `text_delta` / `input_json_delta`
// / `thinking_delta` / `signature_delta`; `message_delta` carries
// `delta.stop_reason` and cumulative `usage.output_tokens`; `message_stop` ends
// the turn; `ping` is a keepalive; `error` is a MID-STREAM failure that must
// not be mistaken for a short but successful turn.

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
            borrow u: AnthStreamUsage => {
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
    mut args_json: string,
}

class AnthStreamState {
    mut thinking: string,
    mut signature: string,
    mut tool_calls: AnthStreamToolCall[],
    mut stop_reason_raw: string?,
    mut model: string?,

    function new() -> AnthStreamState {
        AnthStreamState {
            thinking: "",
            signature: "",
            tool_calls: [],
            stop_reason_raw: null,
            model: null,
        }
    }

    /// The assembled tool calls as canonical content blocks. An argument
    /// fragment stream that never completed decodes as an empty argument map
    /// rather than throwing.
    function tool_uses(self) -> ai.content.ToolUse[] {
        own out: ai.content.ToolUse[] = [];
        for (borrow call in self.tool_calls) {
            own args: map<string, unknown> = if (call.args_json.trim() == "") {
                {}
            } else {
                baml.json.decode<map<string, unknown>>(call.args_json) catch_all (e) {
                    _ => {
                        own empty: map<string, unknown> = {};
                        empty
                    },
                }
            };
            out.push(ai.content.ToolUse {
                id: call.id,
                name: call.name,
                args: own args,
            });
        }
        out
    }
}

function _anth_stream_append_tool_args(
    mut state: AnthStreamState,
    index: int?,
    partial_json: string,
) -> void {
    own wanted = index ?? -1;
    for (borrow mut call in state.tool_calls) {
        if (call.index == wanted) {
            call.args_json = `${call.args_json}${partial_json}`;
            return;
        }
    }
}

function _anth_stream_failure(error: AnthStreamError?, raw: string) -> ai.errors.Failure {
    if borrow reported: AnthStreamError = error {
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

function decode_batch(batch: string, mut state: AnthStreamState) -> ai.stream.Event[] {
    own out: ai.stream.Event[] = [];
    for (borrow raw in ai.stream.decode_sse_batch(batch)) {
        if own data: string = raw.data {
            if (data.trim() == "") {
                continue;
            }
            own ev = baml.json.decode<AnthStreamEvent>(data) catch_all (e) {
                borrow parse => {
                    throw ai.errors.InvalidResponse {
                        provider: "anthropic",
                        message: parse.to_string(),
                        raw_body: data,
                        status_code: null,
                    };
                },
            };
            if borrow event: AnthStreamEvent = ev {
                own t = event.type ?? raw.event ?? "";
                match (t) {
                    "error" => {
                        throw _anth_stream_failure(event.error, data);
                    },
                    "message_start" => {
                        if borrow message: AnthStreamMessage = event.message {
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
                        if borrow block: AnthStreamContentBlock = event.content_block {
                            own kind = block.type ?? "";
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
                                    // A text block may open with content already in it.
                                    if own text: string = block.text {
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
                        if borrow d: AnthStreamDelta = event.delta {
                            own kind = d.type ?? "";
                            match (kind) {
                                "text_delta" => {
                                    if own text: string = d.text {
                                        out.push(ai.stream.TextDelta { text: text });
                                    }
                                    null
                                },
                                "input_json_delta" => {
                                    _anth_stream_append_tool_args(
                                        mut state,
                                        event.index,
                                        d.partial_json ?? "",
                                    );
                                    // Tool input is content with no TextDelta.
                                    if ((d.partial_json ?? "") != "") {
                                        out.push(ai.stream.ContentSeen {});
                                    }
                                    null
                                },
                                "thinking_delta" => {
                                    // Deliberately NOT a TextDelta: thinking is not part
                                    // of the answer the parser will see.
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
                        own stop: ai.content.StopReason? = match (event.delta?.stop_reason) {
                            null => null,
                            borrow s: string => {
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

function _stream_open_failure(own error: baml.errors.Io | baml.errors.Timeout) -> never {
    match (own error) {
        own timeout: baml.errors.Timeout => throw timeout,
        borrow io: baml.errors.Io => throw ai.wire.sse_failure("anthropic", io),
    }
}

function invoke_stream(c: root.Client, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
    own limits = ai.LlmTimeoutOptions._resolve(c.timeout);
    own req = limits._apply(_request(c, input, true, preview = false));
    own started = baml.time.Instant.now();
    own sse = baml.http.send_sse(req) catch (e) {
        baml.errors.Io => _stream_open_failure(own e),
        baml.errors.Timeout => _stream_open_failure(own e),
    };
    own sse_status = sse.status_code;
    own sse_headers = sse.headers.clone();
    own state = baml.sync.Mutex.new(AnthStreamState.new());
    // `require_terminal`: the Messages stream ends with an explicit
    // `message_stop`, which the decoder yields as TurnDone. A connection that
    // closes before it (proxy timeout, dropped socket, provider killing the
    // response mid-generation) is a TRUNCATED turn, and without this opt-in the
    // stream would report the partial text as a successful, complete answer.
    own stream = ai.stream.TurnStream.from_sse(
        own sse,
        (batch: string) -> ai.stream.Event[] |own state| {
            state.with((mut s) -> {
                decode_batch(batch, mut s) catch_all (e) {
                    _ => throw ai.errors.normalize(own e),
                }
            })
        },
        require_terminal = "anthropic",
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
