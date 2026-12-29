// The live Anthropic client: one Messages API call per turn, SAP output
// mode (the schema rides in the prompt text; tools are native).
// Mirrors _planv2/pages/02_guides/03_clients/05_the_built_in_clients.md.
//
// PLAN §1.5 — typed wire classes, not JSON blobs. Every request field, every
// response field and every SSE event this client touches is a real BAML class.
// `baml.json.json` shows up in exactly three places, all of them genuinely
// open-ended: the `request_body` passthrough, a tool's `input_schema`, and the
// `cache_control` directive (the `args` of a `${cache(args)}` in the prompt,
// sent as written).
//
// Layering, so a future `vertex` package can reuse this: BODY construction
// (`messages_request` / `messages_body`) is factored away
// from URL/auth/header construction (`_request`). Vertex's
// `rawPredict` sends the same body with `model` removed and `anthropic_version`
// added — `BodyParams` + `request_body` express exactly that.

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

// ---------------------------------------------------------------------------
// Request: the typed wire model of POST /v1/messages.

/// A media payload source. `type` selects which of the other fields the API
/// reads: "url" -> url; "base64" -> media_type + data.
class AnthSource {
    type: string,
    media_type: string?,
    data: string?,
    url: string?,
}

class AnthTextBlock {
    type: string,
    text: string,
    // Prompt-caching directive: {"type":"ephemeral"}, or with a lifetime
    // {"type":"ephemeral","ttl":"1h"}. Deliberately untyped: it is the `args`
    // of a `${cache(args)}` in the prompt, sent as written.
    cache_control: baml.json.json?,
}

/// "image" or "document": one {source} shape, different tags. (There is no
/// audio block: the Messages API has no audio input modality at all.)
class AnthMediaBlock {
    type: string,
    source: AnthSource,
    cache_control: baml.json.json?,
}

class AnthToolUseBlock {
    type: string,
    id: string,
    name: string,
    // The arguments object the model produced: arbitrary JSON by definition.
    input: baml.json.json,
    cache_control: baml.json.json?,
}

/// `content` is the plain string for a text-only result and a block list
/// (text, image, document) when the result carries media.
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
    // JSON Schema for the argument object: arbitrary JSON by definition.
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

/// The complete request body. Optional fields are dropped before serialization
/// (see _anth_drop_nulls), so an unset option never reaches the wire.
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
    // Present on `thinking` blocks under extended thinking. Retained here for
    // completeness; ai.content.Reasoning has no signature slot to carry it, so
    // it is not replayable yet (see the report's shared-file requests).
    signature: string?,
    id: string?,
    name: string?,
    input: map<string, unknown>?,
}

/// `usage.output_tokens_details`: the breakdown of `output_tokens`. Under
/// extended thinking (this client's own `ThinkingConfig`) `thinking_tokens` is
/// the count the model generated as internal reasoning.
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
    // Tokens served FROM the prompt cache (billed at a fraction of the input
    // rate) — this is what `cached_input_tokens` means.
    cache_read_input_tokens: int?,
    // Tokens WRITTEN to the prompt cache on this request. Decoded so the
    // number is not silently lost; ai.events.Usage has no slot for it yet.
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

// ---------------------------------------------------------------------------
// Serialization helpers.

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
                        let _ = out.set(key, move kept);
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

// ---------------------------------------------------------------------------
// ai.Prompt lowering.

/// An intermediate lowered message: role plus typed wire content blocks.
/// tool_results marks a user message that is an open tool_result group.
class Message {
    role: string,
    tool_results: bool,
    blocks: AnthBlock[],
}

/// Anthropic carries system content outside the alternating messages list.
/// Keep that split provider-local while preserving the authored prompt roles.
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
    cache_control: baml.json.json?,
) -> void {
    match (cache_control) {
        null => null,
        _ => {
            match (blocks.pop()) {
                let text: AnthTextBlock => {
                    text.cache_control = cache_control.clone();
                    blocks.push(move text);
                },
                let media: AnthMediaBlock => {
                    media.cache_control = cache_control.clone();
                    blocks.push(move media);
                },
                let use: AnthToolUseBlock => {
                    use.cache_control = cache_control.clone();
                    blocks.push(move use);
                },
                let result: AnthToolResultBlock => {
                    result.cache_control = cache_control.clone();
                    blocks.push(move result);
                },
                null => null,
            };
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
        source: source,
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
        let text: ai.content.Text => {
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
            out.push(move lowered);
        }
    }
    out
}

/// (internal) One prompt message as Messages API blocks. Text and media lower
/// exactly as they do for a journal turn; a `${cache(args)}` sets
/// `cache_control` on the block before it (`_anth_apply_cache_control`), and
/// the text on either side is trimmed where it faces the delimiter
/// (`ai.wire.prompt_parts`). A `${cache()}` carries `default_cache_args`.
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
                    blocks.push(move lowered);
                }
                null
            },
            let delimiter: ai.CacheDelimiter => {
                _anth_apply_cache_control(mut blocks, delimiter.args);
                null
            },
            let media: ai.MediaPart => {
                let block = ai.content.Media {
                    media: media,
                    provider_id: null,
                    revised_prompt: null,
                };
                if let lowered: AnthBlock = _lower_block(block, position, preview = preview) {
                    blocks.push(move lowered);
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
                system.push(move block);
            }
            null
        } else {
            let role = if (message.role == "assistant") {
                "assistant"
            } else {
                "user"
            };
            let blocks = _prompt_blocks(message, role, default_cache_args, preview = preview);
            // A message that lowered to nothing (all-whitespace text) is
            // dropped: `content: []` is a 400.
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

// ---------------------------------------------------------------------------
// ai.Journal lowering. Anthropic requires strict user/assistant alternation and
// tool_result blocks in a user message immediately after the assistant
// tool_use message, so consecutive tool results group into ONE user message.

/// (internal) A tool result's `content`: the plain string when the result is
/// text only (one text block, or nothing), the block list otherwise.
function _tool_result_content(move blocks: AnthBlock[]) -> string | AnthBlock[] {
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

/// (internal) Append one tool_result block, extending the trailing group when open.
function _push_tool_result(
    mut msgs: Message[],
    id: string,
    move content: string | AnthBlock[],
    is_error: bool,
) -> void {
    let block = AnthToolResultBlock {
        type: "tool_result",
        tool_use_id: id,
        content: content,
        is_error: is_error,
        cache_control: null,
    };
    // .at returns null on an empty list, covering the no-messages case.
    if let m: Message = msgs.at(msgs.length() - 1) {
        if (m.tool_results) {
            m.blocks.push(move block);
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

/// (internal) ai.RunStarted/ai.ToolRequested/ai.Usage/ai.FinalProduced are not promptable and skip;
/// skipped events never close an open tool_result group.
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
                                blocks.push(move lowered);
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
                        // Dropped: replaying thinking without its signature is
                        // rejected by the API, and ai.content.Reasoning has no
                        // signature field. ai.wire.sanitize_for_client already
                        // drops foreign-client reasoning; this drops the rest.
                        let r: ai.content.Reasoning => null,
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
                        blocks: blocks,
                    });
                }
                null
            },
            let c: ai.events.ToolCompleted => {
                _push_tool_result(
                    mut msgs,
                    c.id,
                    _tool_result_content(
                        _lower_blocks(c.content, "tool_result", preview = preview),
                    ),
                    false,
                );
            },
            let f: ai.events.ToolFailed => {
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
    let out: AnthMessageParam[] = [];
    for (let m in msgs) {
        if let last: AnthMessageParam = out.at(out.length() - 1) {
            if (last.role == m.role) {
                for (let block in m.blocks) {
                    last.content.push(move block);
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

// ---------------------------------------------------------------------------
// Body construction, factored away from URL/auth so a Vertex `rawPredict`
// client can reuse it verbatim.

/// Everything the body builder needs that is not in ai.ModelTurnInput. A host
/// that is not `anthropic.Client` (Vertex, Bedrock) builds one of these.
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
    // The provider journal sanitization compares against, with `model`.
    provider: string,
    // What a `${cache()}` in the prompt sends as `cache_control` — the host
    // client's `default_cache_args()`.
    default_cache_args: baml.json.json,
}

/// The `cache_control` a `${cache()}` sends on the Messages wire: an ephemeral
/// breakpoint with the default 5-minute lifetime. Shared by every client that
/// speaks that wire (`anthropic.Client`, Claude on `google.VertexClient`).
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
        // The API's own default, sent explicitly so the wire shape is stable.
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

/// The typed Messages request for one model turn. Public so a Vertex/Bedrock
/// client can build the identical body and re-target it.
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
    // Sanitize BEFORE lowering: foreign-client reasoning, empty turns and
    // orphaned tool calls are repaired once, in ai.wire, for every provider.
    for (
        let message in _lower_journal(
            ai.wire.sanitize_for_client(input.journal, params.provider, params.model),
            preview = preview,
        )
    ) {
        lowered.push(move message);
    }

    // The API requires a non-empty message list that starts with a user
    // message. Normal role-less prompts already lower to user; these two flags
    // cover the shapes that do not.
    let first_role = lowered.at(0)?.role ?? "";
    // System-only (or assistant-first WITH system content): promote the system
    // blocks into a leading user message — the old first-turn fallback — rather
    // than flattening an otherwise well-formed prompt.
    let promote_system = first_role != "user" && system.length() > 0;
    // Assistant-first with NO system content: there is nothing to promote, so
    // synthesize the leading user turn the API insists on. Without this the
    // request is a guaranteed 400.
    let synthesize_user = lowered.length() > 0 && first_role != "user" && system.length() == 0;
    let system_param: AnthBlock[]? = null;
    let ordered: Message[] = if (promote_system) {
        [
            Message {
                role: "user",
                tool_results: false,
                blocks: system,
            },
        ]
        .concat(lowered)
    } else {
        if (system.length() > 0) {
            system_param = system;
        }
        if (synthesize_user) {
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
        }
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

    // Promoted system blocks are already the first user message; sending them
    // twice would duplicate the instructions.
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
        stop_sequences: params.stop_sequences.clone(),
        thinking: _thinking_param(params.thinking),
        stream: stream_flag,
    }
}

/// The serialized request body: typed request -> json -> drop unset optionals
/// -> deep-merge the caller's `request_body` passthrough (LAST, per P0.3).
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

// ---------------------------------------------------------------------------
// The client: URL, headers, auth.

/// (internal) `?a=1&b=2` for the client's query_params, or "" when there are none.
/// Values are used verbatim: the stdlib has no percent-encoder yet.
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

/// (internal) Defaults, then the caller's headers, then auth. User headers come FIRST so
/// `anthropic-beta` (and `anthropic-dangerous-direct-browser-access`, which the
/// WASM playground needs) are reachable and `anthropic-version` is overridable;
/// `x-api-key` is applied last so a stray header cannot break authentication.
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

/// (internal) The shared request builder: identical body for both paths, plus the
/// `stream: true` flag on the streaming one.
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

/// The request one `invoke` would send, for tests and for debugging.
function render(c: root.Client, input: ai.ModelTurnInput) -> baml.http.Request {
    _request(c, input, false, preview = false)
}

/// The request one `render` would send. URL media remains a URL reference.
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
        // max_tokens, pause_turn, model_context_window_exceeded, unknown.
        _ => ai.content.StopReason.MaxTokens,
    }
}

/// One decoded response -> canonical content blocks and stop reason.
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
            // redacted_thinking and server-tool blocks: nothing canonical to
            // build from them yet.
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

/// One decoded response's usage, null when it reported none.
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

/// (internal) Anthropic's counts, as a response or a stream event reports
/// them, in `ai.events.Usage`'s terms.
function _events_usage(
    input: int?,
    output: int?,
    cache_read: int?,
    cache_creation: int?,
    thinking: int?,
) -> ai.events.Usage {
    ai.events.Usage {
        // Anthropic's input_tokens excludes both cache counts.
        input_tokens: ai.internal.total_input_tokens(input, cache_read, cache_creation),
        output_tokens: output,
        // Cache READS are the cached-input tokens. Cache WRITES
        // (cache_creation_input_tokens) are billed above the normal input
        // rate, so they have their own count.
        cached_input_tokens: cache_read,
        // Extended thinking: the reasoning share of output_tokens.
        reasoning_tokens: thinking,
        cache_write_input_tokens: cache_creation,
        uncached_input_tokens: input,
    }
}

/// The one internal entry point: render, send, normalize — one model turn.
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

/// Streaming usage objects carry only some fields per event, so every field
/// is optional (unlike the non-streaming Usage).
class AnthStreamUsage {
    input_tokens: int?,
    output_tokens: int?,
    cache_read_input_tokens: int?,
    cache_creation_input_tokens: int?,
    output_tokens_details: AnthOutputTokensDetails?,
}

/// One event's usage, with the meanings a non-streamed turn's usage has, and
/// the model it names.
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
    // input_json_delta: one fragment of the tool's argument JSON.
    partial_json: string?,
    thinking: string?,
    signature: string?,
    stop_reason: string?,
    stop_sequence: string?,
}

/// The block `content_block_start` opens.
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

/// The envelope of one SSE `data:` payload.
class AnthStreamEvent {
    type: string?,
    index: int?,
    delta: AnthStreamDelta?,
    content_block: AnthStreamContentBlock?,
    message: AnthStreamMessage?,
    usage: AnthStreamUsage?,
    error: AnthStreamError?,
}

/// One tool call being assembled across `input_json_delta` events.
class AnthStreamToolCall {
    index: int,
    id: string,
    name: string,
    args_json: string,
}

/// What a stream carried that `ai.stream.Event` cannot yet express:
/// tool calls, extended thinking and the raw stop reason. The decoder folds
/// them here so nothing is silently dropped; wiring them to the consumer
/// needs the stdlib extensions listed in the workstream report.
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

    /// The assembled tool calls as canonical content blocks. An argument
    /// fragment stream that never completed decodes as an empty argument map
    /// rather than throwing.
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

function _anth_stream_call_index(state: AnthStreamState, index: int?) -> int? {
    let wanted = index ?? -1;
    for (let i = 0; i < state.tool_calls.length(); i += 1) {
        if (state.tool_calls[i].index == wanted) {
            return i;
        }
    }
    null
}

/// (internal) Preserve a valid in-band provider error and its native type.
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

/// One `SseStream.next()` batch -> provider-agnostic stream events, folding
/// everything Event cannot carry into `state`.
function decode_batch(batch: string, mut state: AnthStreamState) -> ai.stream.Event[] {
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
                                    // A text block may open with content already in it.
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
                                    if let idx: int = _anth_stream_call_index(state, event.index) {
                                        state.tool_calls[idx].args_json = `${state.tool_calls[idx].args_json}${d.partial_json ?? ""}`;
                                    }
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
                    // content_block_stop and ping carry nothing to fold.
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
        let timeout: baml.errors.Timeout => throw timeout.clone(),
        let io: baml.errors.Io => throw ai.wire.sse_failure("anthropic", io),
    }
}

/// The streaming entry point: the same request as `invoke` with
/// `stream: true`, wrapped in an ai.TurnStream over the SSE connection.
function invoke_stream(c: root.Client, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
    let limits = ai.LlmTimeoutOptions._resolve(c.timeout);
    let req = limits._apply(_request(c, input, true, preview = false));
    let started = baml.time.Instant.now();
    let sse = baml.http.send_sse(req) catch (e) {
        baml.errors.Io => _stream_open_failure(e),
        baml.errors.Timeout => _stream_open_failure(e),
    };
    let state = AnthStreamState.new();
    // `require_terminal`: the Messages stream ends with an explicit
    // `message_stop`, which the decoder yields as TurnDone. A connection that
    // closes before it (proxy timeout, dropped socket, provider killing the
    // response mid-generation) is a TRUNCATED turn, and without this opt-in the
    // stream would report the partial text as a successful, complete answer.
    let stream = ai.stream.TurnStream.from_sse(
        sse,
        (batch: string) -> {
            decode_batch(batch, mut state) catch_all (e) {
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
