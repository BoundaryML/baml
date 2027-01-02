/// (internal) Every LOCAL, pre-send rejection in the chat family throws ONE error
/// identity: `ai.errors.InvalidRequest` with a null status code — the class
/// `ResponsesClient`, `GeminiClient`, `ImageClient` and the Bedrock client
/// already use.
///
/// It matters that this is an `ai.errors.Failure` and not
/// `baml.errors.InvalidArgument`: `ai.errors.normalize` flattens a non-Failure
/// into an untyped `baml.errors.UnknownError`, and `ai.Fallback` only advances
/// to the next member on a TYPED failure. A missing key in one member of a
/// fallback chain has to fall through, not abort the chain.
function _reject(provider: string, detail: string) -> ai.errors.InvalidRequest {
    ai.errors.InvalidRequest {
        provider: provider,
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

function _azure_reject(detail: string) -> ai.errors.InvalidRequest {
    _reject("azure", detail)
}

/// (internal) Whether `model` rejects `prompt_cache_breakpoint`. OpenAI added
/// the field with GPT-5.6; every earlier model answers 400
/// ("prompt_cache_breakpoint is not supported on this model") on both Chat
/// Completions and Responses, and caches implicitly whatever the request says.
///
/// The list is the OLD families, because that set is closed and the new one
/// is not: a model this does not recognize is treated as one that takes the
/// field, so a new family works without a change here. A model matches a
/// family by being it or by starting with it plus "-", so "gpt-5" covers
/// "gpt-5-mini" and "gpt-5-2025-08-07" but not "gpt-5.6-luna". A fine-tune
/// (`ft:<base model>:<org>:<suffix>:<id>`) is judged by its base model.
/// Each family is also matched with an "openai." prefix, the model id Bedrock
/// gives an OpenAI model ("openai.gpt-5.5").
///
/// `chat-latest` is a moving alias that points at an old model today.
function _rejects_cache_breakpoint(model: string) -> bool throws never {
    own name = model;
    if (name.starts_with("ft:")) {
        name = name.split(":").at(1) ?? name;
    }
    own families = [
        "gpt-3.5-turbo",
        "gpt-4",
        "gpt-4o",
        "gpt-4.1",
        "gpt-4.5",
        "gpt-5",
        "gpt-5.1",
        "gpt-5.2",
        "gpt-5.3",
        "gpt-5.4",
        "gpt-5.5",
        "o1",
        "o3",
        "o4",
        "chatgpt-4o",
        "chat-latest",
    ];
    for (borrow family in families) {
        for (borrow id in [family, `openai.${family}`]) {
            if (name == id || name.starts_with(`${id}-`)) {
                return true;
            }
        }
    }
    false
}

/// The `prompt_cache_breakpoint` a `${cache()}` sends to `model`:
/// `{"mode": "explicit"}`, the only value the field takes, or null for a model
/// that rejects the field (GPT-5.5 and earlier), where a `${cache()}` sends
/// nothing. The value marks one position; it is not the request-level
/// `prompt_cache_options.mode`, so the request stays in OpenAI's implicit mode.
function default_cache_breakpoint(model: string) -> baml.json.json throws never {
    if (_rejects_cache_breakpoint(model)) {
        null
    } else {
        { "mode": "explicit" }
    }
}

enum ChatAuth {
    Bearer,
    ApiKeyHeader,
    NoAuth,
}

class ChatCompat {
    provider: string,
    base_url: string,
    path: string,
    auth: ChatAuth,
    api_key_env: string?,
    api_key_required: bool,
    // Send an all-text message as `content: "…"` instead of
    // `content: [{"type":"text",…}]`. Strict OpenAI-compatible servers reject
    // the array form; the real OpenAI API accepts both.
    collapse_text_content: bool,
    // Fetch remote image URLs and inline them as base64 data URLs instead of
    // passing the URL through. Ollama's OpenAI-compatible endpoint documents
    // "Base64 encoded image ✓ / Image URL ✗", so an `Image.from_url` prompt is
    // unusable there unless the client resolves it first. Audio is always
    // inlined (`input_audio` has no URL form); PDFs follow `inline_pdf_urls`.
    inline_image_urls: bool,
    // Fetch remote PDF URLs and inline them as base64 `file_data` instead of
    // passing the URL through. First-party Chat Completions has no
    // document-by-URL part, so this is true on every wrapper by default. When
    // false, a PDF URL is sent as
    // `{"type":"file","file":{"type":"input_file","file_url":…,"filename":…}}`,
    // the part the legacy BAML DSL sent under `media_url_handler { pdf
    // "send_url" }`, which many OpenAI-compatible servers accept. Inline PDFs
    // (base64, file-built, `data:`) go out as `file_data` either way.
    inline_pdf_urls: bool,
    // Send `stream_options: {"include_usage": true}` on streaming requests.
    // Only first-party OpenAI documents it; other servers 400 on it.
    send_stream_options: bool,
    max_tokens_key: string,
    // A token ceiling injected when the caller set neither `max_tokens` nor
    // `max_completion_tokens` (Azure requires one). Null everywhere else.
    default_max_tokens: int?,
    default_role: string,
    compat_query: map<string, string>,
    // Send a `${cache(args)}` in the prompt as `prompt_cache_breakpoint` on
    // the content part before it. OpenAI and Azure OpenAI document the field;
    // other OpenAI-compatible servers do not, so everywhere else the delimiter
    // is dropped and the request is the one the prompt would produce without it.
    cache_breakpoints: bool,
    default_cache_args: baml.json.json,

    function new(
        provider: string,
        base_url: string,
        path: string = "/chat/completions",
        auth: ChatAuth = ChatAuth.Bearer,
        api_key_env: string? = null,
        api_key_required: bool = false,
        collapse_text_content: bool = false,
        inline_image_urls: bool = false,
        inline_pdf_urls: bool = true,
        send_stream_options: bool = false,
        max_tokens_key: string = "max_tokens",
        default_max_tokens: int? = null,
        default_role: string = "user",
        own compat_query: map<string, string>? = null,
        cache_breakpoints: bool = false,
        own default_cache_args: baml.json.json = null,
    ) -> ChatCompat {
        own empty: map<string, string> = {};
        ChatCompat {
            provider: provider,
            base_url: base_url,
            path: path,
            auth: auth,
            api_key_env: api_key_env,
            api_key_required: api_key_required,
            collapse_text_content: collapse_text_content,
            inline_image_urls: inline_image_urls,
            inline_pdf_urls: inline_pdf_urls,
            send_stream_options: send_stream_options,
            max_tokens_key: max_tokens_key,
            default_max_tokens: default_max_tokens,
            default_role: default_role,
            compat_query: compat_query ?? empty,
            cache_breakpoints: cache_breakpoints,
            default_cache_args: own default_cache_args,
        }
    }
}

class ChatParams {
    model: string,
    api_key: string?,
    temperature: float?,
    max_tokens: int?,
    max_completion_tokens: int?,
    top_p: float?,
    stop: string[]?,
    seed: int?,
    headers: map<string, string>?,
    query_params: map<string, string>?,
    request_body: baml.json.json?,
    structured_output: bool,

    function new(
        model: string,
        api_key: string? = null,
        temperature: float? = null,
        max_tokens: int? = null,
        max_completion_tokens: int? = null,
        top_p: float? = null,
        own stop: string[]? = null,
        seed: int? = null,
        own headers: map<string, string>? = null,
        own query_params: map<string, string>? = null,
        own request_body: baml.json.json? = null,
        structured_output: bool = false,
    ) -> ChatParams {
        ChatParams {
            model: model,
            api_key: api_key,
            temperature: temperature,
            max_tokens: max_tokens,
            max_completion_tokens: max_completion_tokens,
            top_p: top_p,
            stop: own stop,
            seed: seed,
            headers: own headers,
            query_params: own query_params,
            request_body: own request_body,
            structured_output: structured_output,
        }
    }
}

class ChatTextPart {
    type: string,
    text: string,
}

class ChatImageUrl {
    url: string,
}

class ChatImagePart {
    type: string,
    image_url: ChatImageUrl,
}

class ChatInputAudio {
    data: string,
    format: string,
}

class ChatAudioPart {
    type: string,
    input_audio: ChatInputAudio,
}

class ChatFileData {
    type: string?,
    file_url: string?,
    filename: string,
    file_data: string?,
}

class ChatFilePart {
    type: string,
    file: ChatFileData,
}

/// A content part carrying extra keys beside its own, which is how a
/// `${cache(args)}` in the prompt reaches the wire: chat completions places a
/// cache breakpoint ON A CONTENT PART (`prompt_cache_breakpoint`), while the
/// delimiter sits BETWEEN parts — so the breakpoint goes on the part before the
/// delimiter, and everything up to and including that part is the cached
/// prefix (`_chat_apply_cache_delimiter`).
///
/// `args` is sent AS WRITTEN, including a `null` nested inside it. That is why
/// `to_json` PARKS the extra keys under `_chat_directives_key()` rather than
/// splatting them onto the part: the body then goes through
/// `_chat_prune_nulls`, whose job is to drop the CLIENT's unset options, and it
/// would take an authored `{"ttl": null}` with them. The parked key is opaque
/// to that pass and `_chat_apply_directives` splices it back onto the part
/// immediately afterwards, so the key never reaches the wire.
class ChatExtraPart {
    part: ChatContentPart,
    extra: map<string, baml.json.json>,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            own base = baml.json.from(self.part);
            match (own base) {
                own object: map<string, baml.json.json> => {
                    own out: map<string, baml.json.json> = {};
                    for (own (key, entry_value) in object.entries()) {
                        own _ = out.set(key, own entry_value);
                    }
                    if (self.extra.length() > 0) {
                        own _ = out.set(_chat_directives_key(), baml.json.from(self.extra));
                    }
                    out
                },
                own other => other,
            }
        }
    }
}

function _chat_directives_key() -> string {
    "__baml_directives"
}

type ChatContentPart = ChatTextPart | ChatImagePart | ChatAudioPart | ChatFilePart | ChatExtraPart;

type ChatMessageContent = string | ChatContentPart[];

class ChatToolCallFunction {
    name: string,
    arguments: string,
}

class ChatToolCall {
    id: string,
    type: string,
    fn: ChatToolCallFunction,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            own out: map<string, baml.json.json> = {};
            own _ = out.set("id", self.id);
            own _ = out.set("type", self.type);
            own _ = out.set("function", baml.json.from(self.fn));
            out
        }
    }
}

class ChatMessage {
    role: string,
    content: ChatMessageContent?,
    tool_calls: ChatToolCall[]?,
    tool_call_id: string?,
}

class ChatToolFunction {
    name: string,
    description: string,
    parameters: baml.json.json,
}

class ChatTool {
    type: string,
    fn: ChatToolFunction,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            own out: map<string, baml.json.json> = {};
            own _ = out.set("type", self.type);
            own _ = out.set("function", baml.json.from(self.fn));
            out
        }
    }
}

class ChatStreamOptions {
    include_usage: bool,
}

class ChatJsonSchema {
    name: string,
    strict: bool,
    schema: baml.json.json,
}

class ChatResponseFormat {
    type: string,
    json_schema: ChatJsonSchema,
}

class ChatRequest {
    model: string,
    messages: ChatMessage[],
    temperature: float?,
    max_tokens: int?,
    max_completion_tokens: int?,
    top_p: float?,
    stop: string[]?,
    seed: int?,
    tools: ChatTool[]?,
    tool_choice: string?,
    stream: bool?,
    stream_options: ChatStreamOptions?,
    response_format: ChatResponseFormat?,
}

class CcFunctionCall {
    name: string?,
    arguments: string?,
}

class CcToolCall {
    id: string?,
    type: string?,
    index: int?,
    fn: CcFunctionCall?,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self {
            CcToolCall {
                id: baml.json.to<string?>(baml.json.field(j, "id")),
                type: baml.json.to<string?>(baml.json.field(j, "type")),
                index: baml.json.to<int?>(baml.json.field(j, "index")),
                fn: baml.json.to<CcFunctionCall?>(baml.json.field(j, "function")),
            }
        }
    }
}

class CcImageUrl {
    url: string?,
}

class CcContentPart {
    type: string?,
    text: string?,
    image_url: CcImageUrl?,
}

class CcMessageImage {
    type: string?,
    image_url: CcImageUrl?,
    url: string?,
}

/// Audio output (`gpt-4o-audio-*`), requested through the `request_body`
/// passthrough with `{"modalities":["text","audio"],"audio":{"voice":…,"format":…}}`.
/// The response carries the spoken bytes and their transcript; the format is NOT
/// echoed back, so the mime type is recovered from the request (see
/// `_chat_audio_output_mime`).
class CcMessageAudio {
    id: string?,
    data: string?,
    transcript: string?,
    expires_at: int?,
}

class CcMessage {
    role: string?,
    content: (string | CcContentPart[])?,
    images: CcMessageImage[]?,
    audio: CcMessageAudio?,
    reasoning_content: string?,
    refusal: string?,
    tool_calls: CcToolCall[]?,
}

class CcChoice {
    index: int?,
    message: CcMessage?,
    finish_reason: string?,
}

class CcPromptTokensDetails {
    cached_tokens: int?,
    cache_write_tokens: int?,
}

class CcCompletionTokensDetails {
    reasoning_tokens: int?,
}

class CcUsage {
    prompt_tokens: int?,
    completion_tokens: int?,
    total_tokens: int?,
    prompt_tokens_details: CcPromptTokensDetails?,
    completion_tokens_details: CcCompletionTokensDetails?,
}

class CcError {
    message: string?,
    type: string?,
    code: (string | int)?,
}

function _chat_provider_error(
    error: CcError,
    provider: string,
    raw: string,
) -> ai.errors.ProviderError {
    ai.errors.ProviderError {
        provider: provider,
        message: error.message ?? "the provider reported a failure",
        error_type: error.type,
        error_code: if own code: string | int = error.code {
            code.to_string()
        } else {
            null
        },
        raw_body: raw,
        status_code: null,
    }
}

class CcResponse {
    error: CcError?,
    id: string?,
    model: string?,
    choices: CcChoice[]?,
    usage: CcUsage?,
}

class ChatPromptMessage {
    role: string,
    mut parts: ChatContentPart[],
}

function _chat_media_url(resolved: ai.wire.ResolvedMedia) -> string {
    if own url: string = resolved.url {
        return url;
    }
    `data:${resolved.mime_type};base64,${resolved.base64 ?? ""}`
}

function _chat_audio_format(mime_type: string) -> string {
    own subtype = if (mime_type.starts_with("audio/")) {
        mime_type.slice(6, mime_type.length())
    } else {
        mime_type
    };
    match (subtype) {
        "mpeg" | "mp3" => "mp3",
        "x-wav" => "wav",
        _ => subtype,
    }
}

function _chat_audio_output_mime(request_body: baml.json.json?) -> string {
    own format = baml.json.path_or<string>(request_body, ".audio.format", "wav");
    match (format) {
        "mp3" => "audio/mpeg",
        "pcm16" => "audio/pcm",
        _ => `audio/${format}`,
    }
}

function _chat_media_part(
    media: ai.MediaPart,
    compat: ChatCompat,
    preview: bool = false,
) -> ChatContentPart {
    match (ai.internal.modality(media)) {
        "image" => {
            borrow image = media;
            own resolved = if (preview) {
                ai.wire.resolve_media_preview(image)
            } else {
                ai.wire.resolve_media(image, compat.inline_image_urls)
            };
            if (preview && compat.inline_image_urls && resolved.url != null) {
                throw ai.errors.PreviewUnsupported {
                    provider: compat.provider,
                    detail: "this chat endpoint requires downloaded image bytes during request preview",
                };
            }
            ChatImagePart {
                type: "image_url",
                image_url: ChatImageUrl {
                    url: _chat_media_url(resolved),
                },
            }
        },
        "audio" => {
            borrow audio = media;
            own resolved = if (preview) {
                ai.wire.resolve_media_preview(audio)
            } else {
                ai.wire.resolve_media(audio, true)
            };
            if (preview && resolved.url != null) {
                throw ai.errors.PreviewUnsupported {
                    provider: compat.provider,
                    detail: "chat audio input requires downloaded bytes during request preview",
                };
            }
            ChatAudioPart {
                type: "input_audio",
                input_audio: ChatInputAudio {
                    data: resolved.base64 ?? "",
                    format: _chat_audio_format(resolved.mime_type),
                },
            }
        },
        "pdf" => {
            borrow pdf = media;
            own filename = _file_name(pdf.name() ?? pdf.url());
            if (!compat.inline_pdf_urls) {
                own passthrough = if (preview) {
                    ai.wire.resolve_media_preview(pdf)
                } else {
                    ai.wire.resolve_media(pdf, false)
                };
                if own url: string = passthrough.url {
                    return ChatFilePart {
                        type: "file",
                        file: ChatFileData {
                            type: "input_file",
                            file_url: url,
                            filename: filename,
                            file_data: null,
                        },
                    };
                }
            }
            own resolved = if (preview) {
                ai.wire.resolve_media_preview(pdf)
            } else {
                ai.wire.resolve_media(pdf, true)
            };
            if (preview && resolved.url != null) {
                throw ai.errors.PreviewUnsupported {
                    provider: compat.provider,
                    detail: "chat PDF input requires downloaded bytes during request preview",
                };
            }
            own data = match (resolved.base64) {
                borrow inline: string => inline,
                null => {
                    throw _reject(
                        compat.provider,
                        `OpenAI Chat Completions has no document-by-URL content part, so a PDF must be inlined, and ${resolved.url ?? "this document"} is not a URL this client can fetch (gs:// and other non-HTTP schemes are not supported here). Pass the PDF as base64 or a local file.`,
                    );
                },
            };
            ChatFilePart {
                type: "file",
                file: ChatFileData {
                    type: null,
                    file_url: null,
                    filename: filename,
                    file_data: `data:${resolved.mime_type};base64,${data}`,
                },
            }
        },
        _ => {
            borrow video = media;
            throw _reject(
                compat.provider,
                "OpenAI Chat Completions has no video input part; extract frames as images, or use the Realtime API",
            );
        },
    }
}

/// (internal) One content block -> one typed content part. Chat completions imposes no
/// role restriction on media, so every position accepts what the endpoint
/// has a part for — except a `tool` message, whose content is text only, so
/// media in a tool result degrades into a user turn after the run of results
/// (`chat_lower_journal`). There is no video part at all (`_chat_media_part`).
///
///   position    | text   | image   | pdf     | audio   | video
///   system      | Accept | Accept  | Accept  | Accept  | Reject
///   user        | Accept | Accept  | Accept  | Accept  | Reject
///   assistant   | Accept | Accept  | Accept  | Accept  | Reject
///   tool_result | Accept | Degrade | Degrade | Degrade | Reject
function _chat_lower_block(
    block: ai.content.Block,
    compat: ChatCompat,
    preview: bool = false,
) -> ChatContentPart {
    match (block) {
        borrow text: ai.content.Text => ChatTextPart {
            type: "text",
            text: text.text,
        },
        borrow media: ai.content.Media => _chat_media_part(media.media, compat, preview = preview),
    }
}

function _chat_lower_blocks(
    blocks: ai.content.Block[],
    compat: ChatCompat,
    preview: bool = false,
) -> ChatContentPart[] {
    own parts: ChatContentPart[] = [];
    for (borrow block in blocks) {
        parts.push(_chat_lower_block(block, compat, preview = preview));
    }
    parts
}

/// (internal) Put a `${cache(args)}` on the wire: `prompt_cache_breakpoint: args` on
/// the LAST part lowered so far (see ChatExtraPart). Nothing is sent when no
/// part precedes the delimiter in its message, or when `args` is null (a
/// `${cache()}` with no default, which `ai.wire.prompt_parts` removes). A second
/// delimiter with no part in between replaces the first.
function _chat_apply_cache_delimiter(
    mut parts: ChatContentPart[],
    delimiter: ai.CacheDelimiter,
) -> void {
    if (delimiter.args == null) {
        return;
    }
    if own last: ChatContentPart = parts.pop() {
        own extra: map<string, baml.json.json> = {};
        own _ = extra.set("prompt_cache_breakpoint", delimiter.args.clone());
        own inner = match (own last) {
            own marked: ChatExtraPart => {
                own ChatExtraPart { part, extra: _ } = marked;
                part
            },
            own other => other,
        };
        parts.push(ChatExtraPart {
            part: own inner,
            extra: own extra,
        });
    }
}

function _chat_prompt_parts(
    message: ai.PromptMessage,
    compat: ChatCompat,
    preview: bool = false,
) -> ChatContentPart[] {
    if (!compat.cache_breakpoints) {
        return _chat_lower_blocks(ai.wire.prompt_blocks(message), compat, preview = preview);
    }
    own parts: ChatContentPart[] = [];
    for (
        borrow part in ai.wire.prompt_parts(message, default_cache_args = compat.default_cache_args)
    ) {
        match (part) {
            borrow text: string => {
                parts.push(ChatTextPart {
                    type: "text",
                    text: text,
                });
                null
            },
            borrow delimiter: ai.CacheDelimiter => {
                _chat_apply_cache_delimiter(mut parts, delimiter);
                null
            },
            borrow media: ai.MediaPart => {
                parts.push(_chat_media_part(media, compat, preview = preview));
                null
            },
        };
    }
    parts
}

/// (internal) Every part is text — the precondition for `collapse_text_content`. A
/// `ChatExtraPart` never qualifies even when it wraps text: collapsing to a bare
/// string would drop the cache breakpoint it carries.
function _chat_all_text(parts: ChatContentPart[]) -> bool {
    own all = true;
    for (borrow part in parts) {
        match (part) {
            borrow text: ChatTextPart => null,
            _ => {
                all = false;
                null
            },
        };
    }
    all
}

function _chat_content(own parts: ChatContentPart[], collapse: bool) -> ChatMessageContent {
    if (collapse && _chat_all_text(parts)) {
        own text = "";
        for (borrow part in parts) {
            match (part) {
                borrow t: ChatTextPart => {
                    text = `${text}${t.text}`;
                    null
                },
                _ => null,
            };
        }
        return text;
    }
    parts
}

function chat_lower_prompt(
    prompt: ai.Prompt,
    compat: ChatCompat,
    preview: bool = false,
) -> ChatMessage[] {
    own lowered: ChatPromptMessage[] = [];
    for (borrow message in prompt.messages()) {
        own role = match (message.role) {
            "" => compat.default_role,
            "tool" => "user",
            _ => message.role,
        };
        // Breakpoints are placed BEFORE the adjacent-same-role merge, so one
        // stays on the part it was written after even when this message is
        // folded into the previous one.
        own parts = _chat_prompt_parts(message, compat, preview = preview);
        if (lowered.length() > 0 && lowered[lowered.length() - 1].role == role) {
            borrow mut last = lowered[lowered.length() - 1];
            for (own part in parts) {
                last.parts.push(own part);
            }
        } else {
            lowered.push(ChatPromptMessage {
                role: role,
                parts: own parts,
            });
        }
    }
    own out: ChatMessage[] = [];
    for (own message in lowered) {
        own ChatPromptMessage { role, parts } = message;
        out.push(ChatMessage {
            role: role,
            content: _chat_content(own parts, compat.collapse_text_content),
            tool_calls: null,
            tool_call_id: null,
        });
    }
    out
}

function chat_lower_journal(
    j: ai.Journal,
    compat: ChatCompat,
    preview: bool = false,
) -> ChatMessage[] {
    own out: ChatMessage[] = [];
    for (borrow event in j.entries()) {
        match (event) {
            borrow user: ai.events.UserMessage => {
                own parts = _chat_lower_blocks(user.content, compat, preview = preview);
                out.push(ChatMessage {
                    role: "user",
                    content: _chat_content(own parts, true),
                    tool_calls: null,
                    tool_call_id: null,
                });
                null
            },
            borrow assistant: ai.events.AssistantMessage => {
                own parts: ChatContentPart[] = [];
                own calls: ChatToolCall[] = [];
                for (borrow block in assistant.content) {
                    match (block) {
                        borrow content: ai.content.Block => {
                            parts.push(_chat_lower_block(content, compat, preview = preview));
                            null
                        },
                        borrow use: ai.content.ToolUse => {
                            calls.push(ChatToolCall {
                                id: use.id,
                                type: "function",
                                fn: ChatToolCallFunction {
                                    name: use.name,
                                    arguments: baml.json.stringify(use.args),
                                },
                            });
                            null
                        },
                        borrow r: ai.content.Reasoning => null,
                    };
                }
                own content: ChatMessageContent? = if (parts.length() == 0) {
                    null
                } else {
                    _chat_content(own parts, true)
                };
                own tool_calls: ChatToolCall[]? = if (calls.length() == 0) {
                    null
                } else {
                    calls
                };
                if (content != null || tool_calls != null) {
                    out.push(ChatMessage {
                        role: "assistant",
                        content: own content,
                        tool_calls: own tool_calls,
                        tool_call_id: null,
                    });
                }
                null
            },
            borrow completed: ai.events.ToolCompleted => {
                out.push(ChatMessage {
                    role: "tool",
                    content: _chat_content(
                        _chat_lower_blocks(completed.content, compat, preview = preview),
                        true,
                    ),
                    tool_calls: null,
                    tool_call_id: completed.id,
                });
                null
            },
            borrow failed: ai.events.ToolFailed => {
                own err: map<string, string> = { "error": failed.message };
                out.push(ChatMessage {
                    role: "tool",
                    content: baml.json.stringify(err),
                    tool_calls: null,
                    tool_call_id: failed.id,
                });
                null
            },
            _ => null,
        };
    }
    out
}

/// (internal) Keys whose value is a document AUTHORED BY THE CALLER rather than a wire
/// field this file owns. Inside them a `null` is data, not an unset option:
///   * `parameters` — a tool's JSON Schema, where `{"default": null}` and
///     `{"type": ["string", "null"]}` sibling nulls are meaningful, and where a
///     strict-schema server validates what it was given.
///   * `schema` — the output type's JSON Schema under
///     `response_format.json_schema`, for the same reasons.
///
/// The `request_body` passthrough needs no entry here: it is merged AFTER the
/// prune (`chat_render_body`), so it is never walked.
function _chat_is_opaque_key(key: string) -> bool {
    key == "parameters" || key == "schema" || key == _chat_directives_key()
}

/// (internal) Splice each parked directives object back onto the content part that carries
/// it, dropping the reserved key. Runs right after `_chat_prune_nulls` and
/// before the `request_body` passthrough merge, so the authored directives sit
/// on the wire exactly as written and the caller's passthrough still wins last.
function _chat_apply_directives(own j: baml.json.json) -> baml.json.json {
    match (own j) {
        own object: map<string, baml.json.json> => {
            own parked = object.delete(_chat_directives_key());
            own out: map<string, baml.json.json> = {};
            for (own (key, entry_value) in object.entries()) {
                own _ = out.set(key, _chat_apply_directives(own entry_value));
            }
            match (own parked) {
                own directives: map<string, baml.json.json> => {
                    for (own (key, entry_value) in directives.entries()) {
                        own _ = out.set(key, own entry_value);
                    }
                    null
                },
                _ => null,
            };
            out
        },
        own items: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (own item in items) {
                out.push(_chat_apply_directives(own item));
            }
            out
        },
        own other => other,
    }
}

/// (internal) Drop every null-valued map entry, recursively. Typed request classes declare
/// their optional fields, and this is what keeps an unset one off the wire
/// instead of sending `"seed": null`. Runs BEFORE the passthrough merge, so a
/// user's explicit `null` override still deletes a key the client did set.
/// `_chat_is_opaque_key` subtrees are copied verbatim (the aws/google rule).
function _chat_prune_nulls(own j: baml.json.json) -> baml.json.json {
    match (own j) {
        own object: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            for (own (key, value) in object.entries()) {
                match (value) {
                    null => null,
                    _ => {
                        if (_chat_is_opaque_key(key)) {
                            own _ = out.set(key, own value);
                            null
                        } else {
                            own _ = out.set(key, _chat_prune_nulls(own value));
                            null
                        }
                    },
                };
            }
            out
        },
        own items: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (own item in items) {
                out.push(_chat_prune_nulls(own item));
            }
            out
        },
        own other => other,
    }
}

/// (internal) Does the passthrough body mention `key` at all (even as an explicit null)?
/// Used for the Azure max_tokens guard, where "the caller said something about
/// this key" is the question, not "what did they say".
function _chat_body_mentions(overrides: baml.json.json?, key: string) -> bool {
    match (overrides) {
        borrow object: map<string, baml.json.json> => object.has(key),
        _ => false,
    }
}

function _chat_percent_encode(value: string) -> string {
    own unreserved = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~";
    own out = "";
    for (borrow character in value.chars()) {
        if (unreserved.includes(character)) {
            out = `${out}${character}`;
        } else {
            own hex = character.to_utf8().to_hex().to_upper_case();
            own i = 0;
            while (i < hex.length()) {
                out = `${out}%${hex.slice(i, i + 2)}`;
                i += 2;
            }
        }
    }
    out
}

function _chat_url(compat: ChatCompat, params: ChatParams) -> string {
    own query: map<string, string> = {};
    for (own (key, entry_value) in compat.compat_query.entries()) {
        own _ = query.set(key, entry_value);
    }
    if borrow user_query: map<string, string> = params.query_params {
        for (own (key, entry_value) in user_query.entries()) {
            own _ = query.set(key, entry_value);
        }
    }
    own url = `${compat.base_url}${compat.path}`;
    if (query.length() == 0) {
        return url;
    }
    own pairs: string[] = [];
    for (own (key, entry_value) in query.entries()) {
        pairs.push(
            `${_chat_percent_encode(key)}=${_chat_percent_encode(entry_value)}`,
        );
    }
    `${url}?${pairs.join("&")}`
}

/// (internal) content-type, then the caller's headers, then the credential — so the
/// endpoint's own auth header always wins over a user override of the same name.
function _chat_headers(
    compat: ChatCompat,
    params: ChatParams,
    preview: bool = false,
) -> map<string, string> {
    own headers: map<string, string> = { "content-type": "application/json" };
    if borrow user_headers: map<string, string> = params.headers {
        for (own (name, entry_value) in user_headers.entries()) {
            own _ = headers.set(name.to_lower_case(), entry_value);
        }
    }
    if (!preview) {
        own key = params.api_key;
        if (key == null && compat.api_key_required) {
            throw _reject(
                compat.provider,
                `${compat.provider} needs an API key: pass api_key, or set ${compat.api_key_env ?? "the provider's environment variable"}`,
            );
        }
        if own credential: string = key {
            match (compat.auth) {
                ChatAuth.Bearer => {
                    own _ = headers.set("authorization", `Bearer ${credential}`);
                    null
                },
                ChatAuth.ApiKeyHeader => {
                    own _ = headers.set("api-key", credential);
                    null
                },
                ChatAuth.NoAuth => null,
            };
        }
    }
    headers
}

function _chat_tools(toolbox: ai.tools.Toolbox) -> ChatTool[]? {
    if (toolbox.is_empty()) {
        return null;
    }
    own tools: ChatTool[] = [];
    for (borrow tool in toolbox.list()) {
        tools.push(ChatTool {
            type: "function",
            fn: ChatToolFunction {
                name: tool.name,
                description: tool.description,
                parameters: baml.json.from(tool.input_schema),
            },
        });
    }
    tools
}

function chat_build_request(
    compat: ChatCompat,
    params: ChatParams,
    input: ai.ModelTurnInput,
    structured: StructuredOutput?,
    stream: bool,
    preview: bool = false,
) -> ChatRequest {
    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    own messages = chat_lower_prompt(prompt, compat, preview = preview);
    own journal = ai.wire.degrade_tool_media(
        ai.wire.sanitize_for_client(input.journal, compat.provider, params.model),
        [],
    );
    for (own message in chat_lower_journal(journal, compat, preview = preview)) {
        messages.push(own message);
    }

    own max_tokens: int? = if (compat.max_tokens_key == "max_completion_tokens") {
        null
    } else {
        params.max_tokens
    };
    own max_completion_tokens: int? = if (compat.max_tokens_key == "max_completion_tokens") {
        params.max_completion_tokens ?? params.max_tokens
    } else {
        params.max_completion_tokens
    };
    if (
        max_tokens == null
            && max_completion_tokens == null
            && !_chat_body_mentions(params.request_body, "max_tokens")
            && !_chat_body_mentions(params.request_body, "max_completion_tokens")
    ) {
        if own floor: int = compat.default_max_tokens {
            if (compat.max_tokens_key == "max_completion_tokens") {
                max_completion_tokens = floor;
            } else {
                max_tokens = floor;
            }
        }
    }

    own tools = _chat_tools(input.toolbox);
    own tool_choice: string? = if (tools == null) { null } else { "auto" };
    own stream_flag: bool? = if (stream) { true } else { null };
    own stream_options: ChatStreamOptions? = if (stream && compat.send_stream_options) {
        ChatStreamOptions {
            include_usage: true,
        }
    } else {
        null
    };

    ChatRequest {
        model: params.model,
        messages: own messages,
        temperature: params.temperature,
        max_tokens: max_tokens,
        max_completion_tokens: max_completion_tokens,
        top_p: params.top_p,
        stop: params.stop.clone(),
        seed: params.seed,
        tools: own tools,
        tool_choice: tool_choice,
        stream: stream_flag,
        stream_options: own stream_options,
        response_format: match (structured) {
            borrow plan: StructuredOutput => {
                ChatResponseFormat {
                    type: "json_schema",
                    json_schema: ChatJsonSchema {
                        name: plan.name(),
                        strict: true,
                        schema: plan.schema.clone(),
                    },
                }
            },
            null => null,
        },
    }
}

function chat_structured_output(
    compat: ChatCompat,
    params: ChatParams,
    input: ai.ModelTurnInput,
) -> StructuredOutput? {
    if (params.structured_output) {
        structured_output(input.output_type, compat.provider)
    } else {
        null
    }
}

function chat_render_body(compat: ChatCompat, params: ChatParams, request: ChatRequest) -> string {
    own body = _chat_apply_directives(_chat_prune_nulls(baml.json.from(request)));
    baml.json.stringify(ai.wire.merge_request_body(body, params.request_body))
}

function chat_render(
    compat: ChatCompat,
    params: ChatParams,
    input: ai.ModelTurnInput,
    structured: StructuredOutput?,
    stream: bool,
) -> baml.http.Request {
    own request = chat_build_request(compat, params, input, structured, stream, preview = false);
    baml.http.Request {
        method: "POST",
        url: _chat_url(compat, params),
        headers: _chat_headers(compat, params),
        body: chat_render_body(compat, params, request),
    }
}

function chat_preview(
    compat: ChatCompat,
    params: ChatParams,
    input: ai.ModelTurnInput,
) -> baml.http.Request {
    own request = chat_build_request(
        compat,
        params,
        input,
        chat_structured_output(compat, params, input),
        false,
        preview = true,
    );
    baml.http.Request {
        method: "POST",
        url: _chat_url(compat, params),
        headers: _chat_headers(compat, params, preview = true),
        body: chat_render_body(compat, params, request),
    }
}

function chat_stop_reason(reason: string) -> ai.content.StopReason {
    match (reason) {
        "tool_calls" | "function_call" => ai.content.StopReason.ToolUse,
        "length" | "max_tokens" => ai.content.StopReason.MaxTokens,
        "content_filter" => ai.content.StopReason.Refused,
        _ => ai.content.StopReason.Complete,
    }
}

function _chat_media_block(url: string) -> ai.content.Media {
    if (url.starts_with("data:")) {
        if own separator: int = url.index_of(";base64,") {
            return ai.content.Media.new(value = baml.media.Image.from_base64(
                url.slice(separator + 8, url.length()),
                url.slice(5, separator),
            ));
        }
    }
    ai.content.Media.new(value = baml.media.Image.from_url(url, null))
}

/// (internal) A tool call's `arguments` is a JSON *string* the model produced, so it can be
/// malformed (a truncated call, a model that emitted prose). Degrading to `{}`
/// would hand the runner an empty-argument invocation of a real tool and tell
/// nobody the arguments were discarded, so an undecodable payload is a
/// `ParseFailed` carrying the raw string.
function _chat_tool_args(raw: string, provider: string) -> map<string, unknown> {
    baml.json.decode<map<string, unknown>>(raw) catch_all (e) {
        _ => throw ai.errors.ParseFailed {
            provider: provider,
            raw_output: raw,
        },
    }
}

function _chat_push_tool_uses(
    mut content: ai.content.ModelBlock[],
    calls: CcToolCall[],
    provider: string,
) -> void {
    for (borrow call in calls) {
        own empty: map<string, unknown> = {};
        own args = match (call.fn?.arguments) {
            borrow raw: string => {
                if (raw.trim() == "") {
                    empty
                } else {
                    _chat_tool_args(raw, provider)
                }
            },
            null => empty,
        };
        content.push(ai.content.ToolUse {
            id: call.id ?? "",
            name: call.fn?.name ?? "",
            args: own args,
        });
    }
}

function chat_parse(
    response: CcResponse,
    provider: string,
    raw: string,
    audio_mime: string = "audio/wav",
) -> ai.ModelTurn {
    if borrow reported: CcError = response.error {
        throw _chat_provider_error(reported, provider, raw);
    }
    borrow choices: CcChoice[] = response.choices else {
        throw ai.errors.InvalidResponse {
            provider: provider,
            message: "the chat response is missing a choice or its message",
            raw_body: raw,
            status_code: null,
        };
    };
    if (choices.length() == 0) {
        throw ai.errors.InvalidResponse {
            provider: provider,
            message: "the chat response is missing a choice or its message",
            raw_body: raw,
            status_code: null,
        };
    }
    borrow choice = choices[0];
    borrow message: CcMessage = choice.message else {
        throw ai.errors.InvalidResponse {
            provider: provider,
            message: "the chat response is missing a choice or its message",
            raw_body: raw,
            status_code: null,
        };
    };

    own content: ai.content.ModelBlock[] = [];
    if own reasoning: string = message.reasoning_content {
        if (reasoning != "") {
            content.push(ai.content.Reasoning { summary: reasoning });
        }
    }
    match (message.content) {
        borrow text: string => {
            content.push(ai.content.Text { text: text });
            null
        },
        borrow parts: CcContentPart[] => {
            for (borrow part in parts) {
                own kind = part.type ?? "";
                if (kind == "image_url") {
                    if own url: string = part.image_url?.url {
                        content.push(_chat_media_block(url));
                    }
                    null
                } else {
                    if own text: string = part.text {
                        content.push(ai.content.Text { text: text });
                    }
                    null
                };
            }
            null
        },
        null => null,
    };
    if borrow images: CcMessageImage[] = message.images {
        for (borrow image in images) {
            if own url: string = image.image_url?.url ?? image.url {
                content.push(_chat_media_block(url));
            }
        }
    }
    if borrow audio: CcMessageAudio = message.audio {
        if own transcript: string = audio.transcript {
            if (transcript != "") {
                content.push(ai.content.Text { text: transcript });
            }
        }
        if own data: string = audio.data {
            if (data != "") {
                content.push(ai.content.Media.new(
                    value = baml.media.Audio.from_base64(data, audio_mime),
                    provider_id = audio.id,
                ));
            }
        }
    }
    own has_calls = false;
    if borrow calls: CcToolCall[] = message.tool_calls {
        has_calls = calls.length() > 0;
        _chat_push_tool_uses(mut content, calls, provider);
    }
    if own refusal: string = message.refusal {
        content.push(ai.content.Text { text: refusal });
    }

    own stop = if (has_calls) {
        ai.content.StopReason.ToolUse
    } else if (message.refusal != null) {
        ai.content.StopReason.Refused
    } else {
        match (choice.finish_reason) {
            borrow reason: string => chat_stop_reason(reason),
            null => ai.content.StopReason.Complete,
        }
    };

    ai.ModelTurn {
        calls: [],
        child_turns: [],
        content: own content,
        stop_reason: stop,
    }
}

function chat_usage(usage: CcUsage?) -> ai.events.Usage? {
    match (usage) {
        borrow u: CcUsage => {
            ai.events.Usage {
                input_tokens: u.prompt_tokens,
                output_tokens: u.completion_tokens,
                cached_input_tokens: u.prompt_tokens_details?.cached_tokens,
                reasoning_tokens: u.completion_tokens_details?.reasoning_tokens,
                cache_write_input_tokens: u.prompt_tokens_details?.cache_write_tokens,
                // prompt_tokens counts the cached share and the cache writes too.
                uncached_input_tokens: ai.internal.uncached_input_tokens(
                    u.prompt_tokens,
                    u.prompt_tokens_details?.cached_tokens,
                    cache_write = u.prompt_tokens_details?.cache_write_tokens,
                ),
            }
        },
        null => null,
    }
}

/// (internal) Transport + classification for the non-streaming path. This mirrors
/// `ai.wire.send_as_with_wire` but decodes through `baml.json.to`, which honours
/// the `baml.FromJson` override that maps the `function` wire key onto
/// `CcToolCall.fn` — so the ModelCall wire record is built inline here with the
/// same shape `send_as_with_wire` produces.
function _chat_send(
    request: baml.http.Request,
    provider: string,
    requested_model: string,
    capture_wire: bool = true,
    audio_mime: string = "audio/wav",
) -> ai.ModelTurn {
    own started = baml.time.Instant.now();
    own response = baml.http.send(request) catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        borrow io: baml.errors.Io => throw ai.wire.transport_failure(provider, io),
        _ => throw e,
    };
    own text = response.text() catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw ai.errors.NetworkFailure {
                status_code: null,
                provider: provider,
                detail: "the response body could not be read completely",
                raw_body: null,
            };
        },
    };
    if (!response.ok()) {
        throw ai.errors.classify_http(
            provider,
            response.status_code,
            text,
            headers = response.headers,
        );
    }
    own decoded = baml.json.to<CcResponse>(baml.json.parse(text)) catch_all (e) {
        borrow parse => {
            throw ai.errors.InvalidResponse {
                provider: provider,
                message: parse.to_string(),
                raw_body: text,
                status_code: response.status_code,
            };
        },
    };
    own turn = chat_parse(decoded, provider, text, audio_mime = audio_mime);
    own elapsed = started.elapsed();
    own call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: provider,
            model: requested_model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: own started,
            duration: own elapsed,
            ttft: null,
        },
        http_request: if (capture_wire) {
            baml.http.Request {
                method: request.method,
                url: ai.wire.redact_url_secrets(request.url),
                headers: ai.wire.redact_request_headers(request.headers),
                body: request.body,
            }
        } else {
            null
        },
        http_response: ai.events.HttpResponse {
            status: response.status_code,
            headers: response.headers.clone(),
            body: if (capture_wire) { text } else { null },
        },
        sse_responses: null,
    };
    ai.internal.with_own_call(
        own turn,
        own call,
        chat_usage(decoded.usage),
        requested_model,
        decoded.model,
    )
}

function chat_invoke(
    compat: ChatCompat,
    params: ChatParams,
    input: ai.ModelTurnInput,
    capture_wire: bool = true,
    timeout_options: ai.LlmTimeoutOptions? = null,
) -> ai.ModelTurn {
    own limits = match (timeout_options) {
        borrow t: ai.LlmTimeoutOptions => t.clone(),
        null => ai.LlmTimeoutOptions._resolve(null),
    };
    own structured = chat_structured_output(compat, params, input);
    own request = limits._apply(chat_render(compat, params, input, structured, false));
    own turn = _chat_send(
        request,
        compat.provider,
        params.model,
        capture_wire = capture_wire,
        audio_mime = _chat_audio_output_mime(params.request_body),
    );
    match (structured) {
        borrow plan: StructuredOutput => with_structured_output(own turn, plan, compat.provider),
        null => turn,
    }
}

class CcDelta {
    role: string?,
    content: string?,
    // A refusal streams in its own field, never in `content`. Without this the
    // turn ends empty and the caller never learns the model declined — the
    // non-streaming path surfaces `message.refusal` as text, so this does too.
    refusal: string?,
    reasoning_content: string?,
    tool_calls: CcToolCall[]?,
}

class CcStreamChoice {
    index: int?,
    delta: CcDelta?,
    finish_reason: string?,
}

class CcStreamChunk {
    error: CcError?,
    id: string?,
    model: string?,
    choices: CcStreamChoice[]?,
    usage: CcUsage?,
}

class ChatToolCallBuffer {
    index: int,
    mut id: string,
    mut name: string,
    mut arguments: string,
}

class ChatStreamDecoder {
    provider: string,
    mut calls: ChatToolCallBuffer[],

    function new(provider: string) -> ChatStreamDecoder {
        ChatStreamDecoder {
            provider: provider,
            calls: [],
        }
    }

    function _absorb_call(mut self, delta: CcToolCall, position: int) -> void {
        own index = delta.index ?? position;
        own pos: int? = null;
        own i = 0;
        while (i < self.calls.length()) {
            if (self.calls[i].index == index) {
                pos = i;
                break;
            }
            i += 1;
        }
        own slot = match (pos) {
            borrow i: int => i,
            null => {
                self.calls.push(ChatToolCallBuffer {
                    index: index,
                    id: "",
                    name: "",
                    arguments: "",
                });
                self.calls.length() - 1
            },
        };
        borrow mut buffer = self.calls[slot];
        if own id: string = delta.id {
            buffer.id = id;
        }
        if own name: string = delta.fn?.name {
            buffer.name = `${buffer.name}${name}`;
        }
        if own fragment: string = delta.fn?.arguments {
            buffer.arguments = `${buffer.arguments}${fragment}`;
        }
    }

    function decode(mut self, batch: string) -> ai.stream.Event[] {
        own out: ai.stream.Event[] = [];
        for (borrow raw in ai.stream.decode_sse_batch(batch)) {
            if own data: string = raw.data {
                if (data.trim() == "[DONE]") {
                    out.push(ai.stream.TurnDone {});
                } else {
                    own parsed: CcStreamChunk? = baml.json.to<CcStreamChunk>(
                        baml.json.parse(data),
                    ) catch_all (e) {
                        _ => null,
                    };
                    // A payload that claims to be a chunk (`{…}`) but does not
                    // decode is DATA LOSS, not noise: silently skipping it drops
                    // whatever text or tool fragment it carried. Anything else —
                    // a blank line, an OpenRouter `: PROCESSING` keepalive, a
                    // vendor sentinel — is still ignored.
                    if (parsed == null && data.trim().starts_with("{")) {
                        throw ai.errors.InvalidResponse {
                            provider: self.provider,
                            message: "the chat stream event could not be decoded",
                            raw_body: data,
                            status_code: null,
                        };
                    }
                    if borrow chunk: CcStreamChunk = parsed {
                        if borrow reported: CcError = chunk.error {
                            throw _chat_provider_error(reported, self.provider, data);
                        }
                        if borrow choices: CcStreamChoice[] = chunk.choices {
                            if (choices.length() > 0) {
                                borrow choice = choices[0];
                                if own text: string = choice.delta?.content {
                                    if (text != "") {
                                        out.push(ai.stream.TextDelta { text: text });
                                    }
                                }
                                if own refusal: string = choice.delta?.refusal {
                                    if (refusal != "") {
                                        out.push(ai.stream.TextDelta { text: refusal });
                                    }
                                }
                                own other_content = (choice.delta?.reasoning_content ?? "") != "";
                                if borrow deltas: CcToolCall[] = choice.delta?.tool_calls {
                                    own position = 0;
                                    while (position < deltas.length()) {
                                        borrow call = deltas[position];
                                        if ((call.fn?.arguments ?? "") != "") {
                                            other_content = true;
                                        }
                                        self._absorb_call(call, position);
                                        position += 1;
                                    }
                                }
                                if (other_content) {
                                    out.push(ai.stream.ContentSeen {});
                                }
                                if own reason: string = choice.finish_reason {
                                    out.push(ai.stream.TurnMeta {
                                        stop_reason: chat_stop_reason(reason),
                                        usage: null,
                                        resolved_model: chunk.model,
                                    });
                                }
                            }
                        }
                        if borrow usage: CcUsage = chunk.usage {
                            out.push(ai.stream.TurnMeta {
                                stop_reason: null,
                                usage: chat_usage(usage),
                                resolved_model: chunk.model,
                            });
                        }
                    }
                }
            }
        }
        out
    }

    function tool_uses(self) -> ai.content.ToolUse[] {
        own out: ai.content.ToolUse[] = [];
        for (borrow buffer in self.calls) {
            own empty: map<string, unknown> = {};
            own args = if (buffer.arguments.trim() == "") {
                empty
            } else {
                _chat_tool_args(buffer.arguments, self.provider)
            };
            out.push(ai.content.ToolUse {
                id: buffer.id,
                name: buffer.name,
                args: own args,
            });
        }
        out
    }
}

function _chat_stream_open_failure(
    provider: string,
    own error: baml.errors.Io
        | baml.errors.Timeout
        | baml.errors.InvalidArgument
        | baml.panics.Cancelled,
) -> never {
    match (own error) {
        own timeout: baml.errors.Timeout => throw timeout,
        own cancelled: baml.panics.Cancelled => throw cancelled,
        borrow io: baml.errors.Io => throw ai.wire.sse_failure(provider, io),
        own invalid: baml.errors.InvalidArgument => throw invalid,
    }
}

function chat_invoke_stream(
    compat: ChatCompat,
    params: ChatParams,
    input: ai.ModelTurnInput,
    capture_wire: bool = true,
    timeout_options: ai.LlmTimeoutOptions? = null,
) -> ai.stream.TurnStream {
    if (params.structured_output) {
        throw _reject(
            compat.provider,
            "structured outputs do not stream yet; call the function without streaming, or use a client without structured_output",
        );
    }
    own limits = match (timeout_options) {
        borrow t: ai.LlmTimeoutOptions => t.clone(),
        null => ai.LlmTimeoutOptions._resolve(null),
    };
    own request = limits._apply(chat_render(compat, params, input, null, true));
    own decoder = baml.sync.Mutex.new(ChatStreamDecoder.new(provider = compat.provider));
    own started = baml.time.Instant.now();
    own sse = baml.http.send_sse(request) catch_all (e) {
        _ => _chat_stream_open_failure(compat.provider, own e),
    };
    own sse_status = sse.status_code;
    own sse_headers = sse.headers.clone();
    // Chat completions has an explicit terminator — the literal `data: [DONE]`
    // — so a connection that ends without it lost data. `require_terminal` makes
    // the stream throw `ai.errors.NetworkFailure` there instead of reporting the
    // partial text as a completed turn, which is what silently fed truncated
    // answers to `require_done` / `Retry`.
    own stream = ai.stream.TurnStream.from_sse(
        own sse,
        (batch: string) -> |own decoder| {
            decoder.with((mut d) -> {
                d.decode(batch) catch_all (e) {
                    _ => throw ai.errors.normalize(own e),
                }
            })
        },
        require_terminal = compat.provider,
        timeout_options = limits,
        dispatched = started,
    );
    own call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: compat.provider,
            model: params.model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: started.clone(),
            duration: null,
            ttft: null,
        },
        http_request: if (capture_wire) {
            baml.http.Request {
                method: request.method,
                url: ai.wire.redact_url_secrets(request.url),
                headers: ai.wire.redact_request_headers(request.headers),
                body: request.body,
            }
        } else {
            null
        },
        http_response: ai.events.HttpResponse {
            status: sse_status,
            headers: own sse_headers,
            body: null,
        },
        sse_responses: if (capture_wire) { [] } else { null },
    };
    stream._wire_call = call;
    stream._requested_model = params.model;
    stream._call_started = started;
    stream._ttft_from = baml.time.Instant.now();
    stream._capture_sse = capture_wire;
    stream
}
