function _is_unreserved_byte(byte: int) -> bool {
    (byte >= 48 && byte <= 57)
        || (byte >= 65 && byte <= 90)
        || (byte >= 97 && byte <= 122)
        || byte == 45
        || byte == 46
        || byte == 95
        || byte == 126
}

/// Percent-encode `value` as a single URI path label: `/` becomes `%2F` and
/// `:` becomes `%3A`, so a Bedrock ARN or inference-profile id survives as one
/// path segment. Also used for query-parameter keys and values, whose SigV4
/// canonical form re-encodes with the same unreserved set.
function encode_path_label(value: string) -> string {
    let hex = "0123456789ABCDEF";
    let out: string[] = [];
    for (let byte in value.to_utf8().to_array()) {
        if (_is_unreserved_byte(byte)) {
            out.push(baml.String.from_code_points([byte]));
        } else {
            out.push(`%${hex.at(byte / 16) ?? ""}${hex.at(byte % 16) ?? ""}`);
        }
    }
    out.join("")
}

function converse_model_path(model_id: string, stream: bool = false) -> string {
    let action = if (stream) {
        "converse-stream"
    } else {
        "converse"
    };
    `/model/${encode_path_label(model_id)}/${action}`
}

class S3Location {
    uri: string,
    bucketOwner: string?,
}

class MediaSource {
    bytes: string?,
    s3Location: S3Location?,
}

class ImageBlock {
    format: string,
    source: MediaSource,
}

class VideoBlock {
    format: string,
    source: MediaSource,
}

class DocumentBlock {
    format: string,
    name: string,
    source: MediaSource,
}

class AudioBlock {
    format: string,
    source: MediaSource,
}

class CachePointBlock {
    type: string,
}

function _default_cache_point() -> baml.json.json {
    let point: baml.json.json = { "type": "default" };
    point
}

class ToolUseBlock {
    toolUseId: string,
    name: string,
    input: map<string, unknown>,
}

class ToolResultBlock {
    toolUseId: string,
    content: ContentBlock[],
    status: string?,
}

class ContentBlock {
    text: string?,
    image: ImageBlock?,
    video: VideoBlock?,
    document: DocumentBlock?,
    audio: AudioBlock?,
    toolUse: ToolUseBlock?,
    toolResult: ToolResultBlock?,
    // `baml.json.json`, not `CachePointBlock`: a `${cache(args)}` in the
    // prompt supplies this value and it goes on the wire as written.
    cachePoint: baml.json.json?,

    function of_text(text: string) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            text: text,
        }
    }

    function of_image(image: ImageBlock) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            image: image,
        }
    }

    function of_video(video: VideoBlock) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            video: video,
        }
    }

    function of_document(document: DocumentBlock) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            document: document,
        }
    }

    function of_audio(audio: AudioBlock) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            audio: audio,
        }
    }

    function of_tool_use(tool_use: ToolUseBlock) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            toolUse: tool_use,
        }
    }

    function of_tool_result(tool_result: ToolResultBlock) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            toolResult: tool_result,
        }
    }

    function of_cache_delimiter(args: baml.json.json) -> ContentBlock {
        ContentBlock {
            ..._empty_content_block(),
            cachePoint: args,
        }
    }
}

function _empty_content_block() -> ContentBlock {
    ContentBlock {
        text: null,
        image: null,
        video: null,
        document: null,
        audio: null,
        toolUse: null,
        toolResult: null,
        cachePoint: null,
    }
}

class SystemContentBlock {
    text: string?,
    cachePoint: baml.json.json?,

    function of_text(text: string) -> SystemContentBlock {
        SystemContentBlock {
            text: text,
            cachePoint: null,
        }
    }

    function of_cache_point() -> SystemContentBlock {
        SystemContentBlock.of_cache_delimiter(_default_cache_point())
    }

    function of_cache_delimiter(args: baml.json.json) -> SystemContentBlock {
        SystemContentBlock {
            text: null,
            cachePoint: args,
        }
    }
}

class Message {
    role: string,
    content: ContentBlock[],
}

class InferenceConfig {
    maxTokens: int?,
    temperature: float?,
    topP: float?,
    stopSequences: string[]?,
}

class ToolInputSchema {
    json_schema: baml.json.json,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            let out: map<string, baml.json.json> = {};
            let _ = out.set("json", self.json_schema);
            out
        }
    }
}

class ToolSpec {
    name: string,
    description: string?,
    inputSchema: ToolInputSchema,
}

class ToolEntry {
    toolSpec: ToolSpec?,
    cachePoint: CachePointBlock?,

    function of_spec(spec: ToolSpec) -> ToolEntry {
        ToolEntry {
            toolSpec: spec,
            cachePoint: null,
        }
    }

    function of_cache_point() -> ToolEntry {
        ToolEntry {
            toolSpec: null,
            cachePoint: CachePointBlock { type: "default" },
        }
    }
}

class SpecificToolChoice {
    name: string,
}

class ToolChoice {
    auto: map<string, unknown>?,
    any: map<string, unknown>?,
    tool: SpecificToolChoice?,
}

class ToolConfig {
    tools: ToolEntry[],
    toolChoice: ToolChoice?,
}

class ConverseRequest {
    messages: Message[],
    system: SystemContentBlock[]?,
    inferenceConfig: InferenceConfig?,
    toolConfig: ToolConfig?,
    additionalModelRequestFields: baml.json.json?,
}

// ---------------------------------------------------------------------------
// 3. Null pruning
//
// `baml.json.from` emits `"field": null` for an unset optional, but the
// Converse endpoint expects absent members (the SDK serializer uses
// `skip_serializing_if = Option::is_none` throughout,
// `forks/aws-bedrock/src/lib.rs:269-276`), and an externally tagged union with
// eight null members is not a union at all. So the serialized request is run
// through `_prune_nulls` before it goes on the wire.
//
// Four keys are copied VERBATIM without recursing, because their values are
// authored elsewhere (by the user or by the model) and a `null` inside them is
// meaningful data rather than an unset member:
//
//   * `additionalModelRequestFields` — the model-specific parameter blob;
//   * `json` — a tool's `inputSchema.json` (a JSON Schema may legitimately
//     say `{"default": null}`);
//   * `cachePoint` — the `args` of a `${cache(args)}` in the prompt, which
//     this client sends as written;
//   * `input` — a replayed `toolUse.input`, i.e. the arguments the MODEL
//     authored for a tool call. Pruning them rewrites history: a tool whose
//     schema has nullable parameters would see its explicit `"filter": null`
//     silently become absent on every replay turn. `input` is the only key
//     with that name in a Converse request body (the tool schema lives under
//     `inputSchema.json`, itself already opaque), so a flat key test is
//     enough.
//
// A `null` value is dropped before the key is even consulted, so a null blob
// (no passthrough configured) still disappears.
// ---------------------------------------------------------------------------

function _is_opaque_key(key: string) -> bool {
    key == "additionalModelRequestFields" || key == "json" || key == "input" || key == "cachePoint"
}

function _prune_nulls(value: baml.json.json) -> baml.json.json {
    match (value) {
        let object: map<string, baml.json.json> => {
            let out: map<string, baml.json.json> = {};
            for (let (let key, let member) in object.entries()) {
                match (member) {
                    null => null,
                    _ => {
                        if (_is_opaque_key(key)) {
                            let _ = out.set(key, member);
                            null
                        } else {
                            let _ = out.set(key, _prune_nulls(member));
                            null
                        }
                    },
                };
            }
            out
        },
        let items: baml.json.json[] => {
            let out: baml.json.json[] = [];
            for (let item in items) {
                out.push(_prune_nulls(item));
            }
            out
        },
        _ => value,
    }
}

/// (internal) Every LOCAL, pre-send rejection in this file throws ONE error identity:
/// `ai.errors.InvalidRequest` with a null status code — the same class
/// `converse_url` and `sign` already throw for an unresolvable region or
/// missing credentials. It is an `ai.errors.Failure`, so unlike
/// `baml.errors.InvalidArgument` it survives `BedrockClient.invoke`'s
/// `ai.errors.normalize` with its identity (and its `RetrySafety`) intact
/// instead of being flattened into an untyped `baml.errors.UnknownError`.
function _reject(detail: string) -> ai.errors.InvalidRequest {
    ai.errors.InvalidRequest {
        provider: "aws-bedrock",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

function _is_s3_url(url: string?) -> bool {
    (url ?? "").starts_with("s3://")
}

function _image_format(mime: string) -> string {
    match (mime) {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => throw _reject(`unsupported image format for Bedrock: ${mime}`),
    }
}

function _video_format(mime: string) -> string {
    match (mime) {
        "video/mp4" => "mp4",
        "video/mpeg" => "mpeg",
        "video/mpg" | "video/x-mpg" => "mpg",
        "video/x-ms-wmv" | "video/wmv" => "wmv",
        "video/x-matroska" => "mkv",
        "video/quicktime" => "mov",
        "video/x-flv" => "flv",
        "video/webm" => "webm",
        "video/3gpp" => "three_gp",
        _ => throw _reject(`unsupported video format for Bedrock: ${mime}`),
    }
}

function _audio_format(mime: string) -> string {
    match (mime) {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/aac" => "aac",
        "audio/x-aac" => "x-aac",
        "audio/mp4" => "mp4",
        "audio/m4a" | "audio/x-m4a" => "m4a",
        "audio/x-matroska" => "mka",
        "audio/mpga" => "mpga",
        "audio/pcm" | "audio/x-pcm" | "audio/L16" => "pcm",
        "audio/webm" => "webm",
        _ => throw _reject(`unsupported audio format for Bedrock: ${mime}`),
    }
}

/// (internal) base64 bytes, else an s3:// location. Any other URL is a hard error: Bedrock
/// reads media from the request body or from S3, never from an arbitrary host.
function _media_source(
    resolved: ai.wire.ResolvedMedia,
    kind: string,
    preview: bool = false,
) -> MediaSource {
    if let data: string = resolved.base64 {
        return MediaSource {
            bytes: data,
            s3Location: null,
        };
    }
    if let url: string = resolved.url {
        if (url.starts_with("s3://")) {
            return MediaSource {
                bytes: null,
                s3Location: S3Location {
                    uri: url,
                    bucketOwner: null,
                },
            };
        }
        if (preview) {
            throw ai.errors.PreviewUnsupported {
                provider: "aws-bedrock",
                detail: `Bedrock request preview only supports s3:// ${kind} URLs; it cannot download ${url}`,
            };
        }
        throw _reject(`Bedrock requires s3:// URIs for ${kind} URLs, got: ${url}`);
    }
    throw _reject(`Bedrock ${kind} content could not be resolved`);
}

function _image_block(image: baml.media.Media, preview: bool = false) -> ContentBlock {
    let resolved = if (preview) {
        ai.wire.resolve_media_preview(image)
    } else {
        ai.wire.resolve_media(image, !_is_s3_url(image.url()))
    };
    ContentBlock.of_image(ImageBlock {
        format: _image_format(resolved.mime_type),
        source: _media_source(resolved, "image", preview = preview),
    })
}

function _video_block(video: baml.media.Media, preview: bool = false) -> ContentBlock {
    let resolved = if (preview) {
        ai.wire.resolve_media_preview(video)
    } else {
        ai.wire.resolve_media(video, false)
    };
    ContentBlock.of_video(VideoBlock {
        format: _video_format(resolved.mime_type),
        source: _media_source(resolved, "video", preview = preview),
    })
}

function _document_block(pdf: baml.media.Media, preview: bool = false) -> ContentBlock {
    let resolved = if (preview) {
        ai.wire.resolve_media_preview(pdf)
    } else {
        ai.wire.resolve_media(pdf, !_is_s3_url(pdf.url()))
    };
    if (resolved.mime_type != "application/pdf") {
        throw _reject(
            `unsupported document format for Bedrock: ${resolved.mime_type}`,
        );
    }
    ContentBlock.of_document(DocumentBlock {
        format: "pdf",
        name: "document",
        source: _media_source(resolved, "document", preview = preview),
    })
}

function _audio_block(audio: baml.media.Media, preview: bool = false) -> ContentBlock {
    let resolved = if (preview) {
        ai.wire.resolve_media_preview(audio)
    } else {
        ai.wire.resolve_media(audio, !_is_s3_url(audio.url()))
    };
    ContentBlock.of_audio(AudioBlock {
        format: _audio_format(resolved.mime_type),
        source: _media_source(resolved, "audio", preview = preview),
    })
}

class BedrockPrompt {
    system: SystemContentBlock[],
    messages: Message[],
}

/// (internal) One content block -> its Converse `ContentBlock`, or null when it lowers to
/// nothing. Converse takes every media kind in a conversation message; a tool
/// result carries `text`, `image`, `document` and `video` but has no audio
/// member, so audio in a result degrades into a user turn after the run of results
/// (`_lower_journal`); system content is text only (`_prompt_system`).
///
///   position    | text   | image  | pdf    | audio   | video
///   system      | Accept | Reject | Reject | Reject  | Reject
///   user        | Accept | Accept | Accept | Accept  | Accept
///   assistant   | Accept | Accept | Accept | Accept  | Accept
///   tool_result | Accept | Accept | Accept | Degrade | Accept
function _lower_block(block: ai.content.Block, preview: bool = false) -> ContentBlock? {
    match (block) {
        let text: ai.content.Text => {
            // Converse rejects empty and whitespace-only text blocks, and a
            // rendered prompt routinely produces them around media parts —
            // the same filter the Anthropic client applies.
            if (text.text.trim() == "") {
                null
            } else {
                ContentBlock.of_text(text.text)
            }
        },
        let media: ai.content.Media => {
            match (media.kind()) {
                "image" => _image_block(media.media, preview = preview),
                "audio" => _audio_block(media.media, preview = preview),
                "video" => _video_block(media.media, preview = preview),
                "pdf" => _document_block(media.media, preview = preview),
                _ => throw _reject(
                    `Bedrock does not support media with MIME type ${media.media.effective_mime_type()}`,
                ),
            }
        },
    }
}

function _lower_blocks(blocks: ai.content.Block[], preview: bool = false) -> ContentBlock[] {
    let out: ContentBlock[] = [];
    for (let block in blocks) {
        if let lowered: ContentBlock = _lower_block(block, preview = preview) {
            out.push(lowered);
        }
    }
    out
}

function _prompt_system(
    message: ai.PromptMessage,
    default_cache_args: baml.json.json,
) -> SystemContentBlock[] {
    let blocks: SystemContentBlock[] = [];
    for (let part in ai.wire.prompt_parts(message, default_cache_args = default_cache_args)) {
        match (part) {
            let text: string => {
                if (text.trim() != "") {
                    blocks.push(SystemContentBlock.of_text(text));
                }
                null
            },
            let delimiter: ai.CacheDelimiter => {
                if (
                    _takes_cache_point(
                        blocks.at(blocks.length() - 1)?.cachePoint,
                        blocks.length(),
                        delimiter,
                    )
                ) {
                    blocks.push(SystemContentBlock.of_cache_delimiter(delimiter.args));
                }
                null
            },
            let media: ai.MediaPart => {
                throw _reject("Bedrock system messages do not support media content");
            },
        };
    }
    blocks
}

/// (internal) Whether a `${cache(args)}` becomes a `cachePoint` block at this
/// position. `lowered` is how many blocks its message has produced so far and
/// `previous` is the `cachePoint` member of the last of them.
///
///   * Nothing lowered yet: there is no content before the delimiter to cache,
///     and a `cachePoint` that leads a message is a ValidationException.
///   * The last block is already a `cachePoint`: two in a row mark the same
///     prefix, and each one counts against the four a request may carry.
///   * Null `args`: there is no value to embed, and a null member is dropped
///     from the body, which would leave an empty block behind.
///     (`ai.wire.prompt_parts` has already given a `${cache()}` the client's
///     default, or removed it when there is none; this is the backstop.)
function _takes_cache_point(
    previous: baml.json.json?,
    lowered: int,
    delimiter: ai.CacheDelimiter,
) -> bool {
    if (lowered == 0 || previous != null) {
        return false;
    }
    delimiter.args != null
}

function _prompt_content(
    message: ai.PromptMessage,
    default_cache_args: baml.json.json,
    preview: bool = false,
) -> ContentBlock[] {
    let content: ContentBlock[] = [];
    for (let part in ai.wire.prompt_parts(message, default_cache_args = default_cache_args)) {
        match (part) {
            let text: string => {
                let block = ai.content.Text { text: text };
                if let lowered: ContentBlock = _lower_block(block, preview = preview) {
                    content.push(lowered);
                }
                null
            },
            let delimiter: ai.CacheDelimiter => {
                if (
                    _takes_cache_point(
                        content.at(content.length() - 1)?.cachePoint,
                        content.length(),
                        delimiter,
                    )
                ) {
                    content.push(ContentBlock.of_cache_delimiter(delimiter.args));
                }
                null
            },
            let media: ai.MediaPart => {
                let block = ai.content.Media {
                    media: media,
                    provider_id: null,
                    revised_prompt: null,
                };
                if let lowered: ContentBlock = _lower_block(block, preview = preview) {
                    content.push(lowered);
                }
                null
            },
        };
    }
    content
}

function _conversation_role(role: string) -> string {
    if (role == "assistant") {
        "assistant"
    } else {
        "user"
    }
}

function _lower_prompt(
    prompt: ai.Prompt,
    default_cache_args: baml.json.json,
    preview: bool = false,
) -> BedrockPrompt {
    let system: SystemContentBlock[] = [];
    let messages: Message[] = [];
    for (let message in prompt.messages()) {
        if (message.role == "system") {
            for (let block in _prompt_system(message, default_cache_args)) {
                system.push(block);
            }
            null
        } else {
            let content = _prompt_content(message, default_cache_args, preview = preview);
            // A message that lowered to nothing (all-whitespace text) is
            // dropped: `content: []` is a ValidationException, and a lone
            // `cachePoint` with nothing to cache is no better.
            if (content.length() > 0) {
                messages.push(Message {
                    role: _conversation_role(message.role),
                    content: content,
                });
            }
            null
        };
    }
    BedrockPrompt {
        system: system,
        messages: messages,
    }
}

type PendingMessage = (Message, bool);

/// (internal) `ToolResultBlock.status` "is only supported by Amazon Nova and Anthropic
/// Claude 3 and 4 models" (API_runtime_ToolResultBlock). Sending it to any
/// other family ships a member that model does not accept, so it is gated on a
/// substring of the model id — which covers a bare id
/// (`anthropic.claude-3-5-…`), a cross-region inference profile
/// (`us.amazon.nova-…`) and a full ARN
/// (`…:foundation-model/anthropic.claude-…`) alike. An unrecognized model (a
/// custom-model ARN, a provisioned-throughput ARN, Mistral/Llama/DeepSeek)
/// omits the field; the result's text still carries the error message, so only
/// the flag is lost.
function _supports_tool_result_status(model: string) -> bool {
    let id = model.to_lower_case();
    id.includes("anthropic.claude") || id.includes("amazon.nova")
}

/// (internal) Whether a `${cache()}` sends a `cachePoint` to this model. Converse
/// accepts a checkpoint for Anthropic Claude and Amazon Nova, and answers 403
/// ("You invoked an unsupported model or your request did not allow prompt
/// caching") for the other families it serves — Llama, Mistral, DeepSeek and
/// gpt-oss were checked. So the default is given only to what is known to
/// take one, by the same substring test as `_supports_tool_result_status`. An
/// unrecognized id (an application inference profile ARN, a custom model)
/// gets none; its author writes `${cache({ "type": "default" })}`, which is
/// always sent.
function _supports_cache_point(model: string) -> bool {
    let id = model.to_lower_case();
    id.includes("anthropic.claude") || id.includes("amazon.nova")
}

function _push_tool_result(
    pending: PendingMessage[],
    id: string,
    content: ContentBlock[],
    is_error: bool,
    with_status: bool,
) -> void {
    let status: string? = if (!with_status) {
        null
    } else if (is_error) {
        "error"
    } else {
        "success"
    };
    let block = ContentBlock.of_tool_result(ToolResultBlock {
        toolUseId: id,
        content: content,
        status: status,
    });
    if let last: PendingMessage = pending.at(pending.length() - 1) {
        if (last.1) {
            last.0.content.push(block);
            return;
        }
    }
    pending.push(
        (
            Message {
                role: "user",
                content: [block],
            },
            true,
        ),
    );
}

/// (internal) `ai.RunStarted` / `ai.ToolRequested` / `ai.Usage` / `ai.FinalProduced` are
/// journal-only and skip; skipping never closes an open tool-result group.
function _lower_journal(
    journal: ai.Journal,
    with_status: bool,
    preview: bool = false,
) -> Message[] {
    let pending: PendingMessage[] = [];
    for (let event in journal.entries()) {
        match (event) {
            let user: ai.events.UserMessage => {
                let content = _lower_blocks(user.content, preview = preview);
                if (content.length() > 0) {
                    pending.push(
                        (
                            Message {
                                role: "user",
                                content: content,
                            },
                            false,
                        ),
                    );
                }
                null
            },
            let assistant: ai.events.AssistantMessage => {
                let content: ContentBlock[] = [];
                for (let block in assistant.content) {
                    match (block) {
                        let inner: ai.content.Block => {
                            if let lowered: ContentBlock = _lower_block(inner, preview = preview) {
                                content.push(lowered);
                            }
                            null
                        },
                        let use: ai.content.ToolUse => {
                            content.push(ContentBlock.of_tool_use(ToolUseBlock {
                                toolUseId: use.id,
                                name: use.name,
                                input: use.args,
                            }));
                            null
                        },
                        // Dropped: Converse replays reasoning as
                        // `reasoningContent` with the provider's opaque
                        // `signature`, which `ai.content.Reasoning` (a readable
                        // summary) cannot reproduce; replaying it unsigned is
                        // rejected.
                        let reasoning: ai.content.Reasoning => null,
                    };
                }
                // An assistant turn that lowers to nothing is dropped rather
                // than sent as `content: []`, which Converse rejects with a
                // ValidationException. A reasoning-only turn is exactly that
                // shape, and `ai.wire.sanitize_for_client` KEEPS same-client
                // reasoning, so nothing upstream removes it. Mirrors the
                // Anthropic client's guard in `_lower_journal`.
                if (content.length() > 0) {
                    pending.push(
                        (
                            Message {
                                role: "assistant",
                                content: content,
                            },
                            false,
                        ),
                    );
                }
                null
            },
            let completed: ai.events.ToolCompleted => {
                // A toolResult carries text, image, document and video inline;
                // `ai.wire.degrade_tool_media` has already moved audio out of
                // the result and behind the run of results it belongs to.
                _push_tool_result(
                    pending,
                    completed.id,
                    _lower_blocks(completed.content, preview = preview),
                    false,
                    with_status,
                );
                null
            },
            let failed: ai.events.ToolFailed => {
                _push_tool_result(
                    pending,
                    failed.id,
                    [ContentBlock.of_text(failed.message)],
                    true,
                    with_status,
                );
            },
            _ => null,
        };
    }
    let out: Message[] = [];
    for (let (let message, _) in pending) {
        out.push(message);
    }
    out
}

function _tool_choice(choice: string) -> ToolChoice {
    let empty: map<string, unknown> = {};
    match (choice) {
        "auto" => ToolChoice {
            auto: empty,
            any: null,
            tool: null,
        },
        "any" | "required" => ToolChoice {
            auto: null,
            any: empty,
            tool: null,
        },
        _ => ToolChoice {
            auto: null,
            any: null,
            tool: SpecificToolChoice { name: choice },
        },
    }
}

function _tool_config(
    toolbox: ai.tools.Toolbox,
    tool_choice: string?,
    cache_tools: bool,
) -> ToolConfig? {
    if (toolbox.is_empty()) {
        return null;
    }
    let entries: ToolEntry[] = [];
    for (let tool in toolbox.list()) {
        entries.push(ToolEntry.of_spec(ToolSpec {
            name: tool.name,
            description: tool.description,
            inputSchema: ToolInputSchema {
                json_schema: baml.json.from(tool.input_schema),
            },
        }));
    }
    if (cache_tools) {
        entries.push(ToolEntry.of_cache_point());
    }
    // `toolChoice` is omitted unless the caller asked for one: it is optional
    // in the API, `auto` is the default, and several Bedrock model families
    // reject the field outright.
    let selection: ToolChoice? = match (tool_choice) {
        null => null,
        let choice: string => _tool_choice(choice),
    };
    ToolConfig {
        tools: entries,
        toolChoice: selection,
    }
}

function _inference_config(client: root.BedrockClient) -> InferenceConfig? {
    if let limit: int = client.max_tokens {
        if (limit > 2147483647 || limit < 0) {
            throw _reject(
                `max_tokens value ${limit} is out of the supported range (0..=2147483647)`,
            );
        }
    }
    let stops: string[]? = match (client.stop_sequences) {
        null => null,
        let sequences: string[] => {
            if (sequences.length() == 0) {
                null
            } else {
                sequences
            }
        },
    };
    if (
        client.max_tokens == null
            && client.temperature == null
            && client.top_p == null
            && stops == null
    ) {
        return null;
    }
    InferenceConfig {
        maxTokens: client.max_tokens,
        temperature: client.temperature,
        topP: client.top_p,
        stopSequences: stops,
    }
}

function _system_as_user(system: SystemContentBlock[]) -> Message {
    let content: ContentBlock[] = [];
    for (let block in system) {
        if let text: string = block.text {
            content.push(ContentBlock.of_text(text));
            null
        } else {
            content.push(ContentBlock {
                ..._empty_content_block(),
                cachePoint: block.cachePoint,
            });
            null
        };
    }
    Message {
        role: "user",
        content: content,
    }
}

/// (internal) Converse requires strict user/assistant alternation, and several paths here
/// can put two same-role messages side by side: a dropped assistant turn (a
/// reasoning-only reply lowers to no content) leaves the user turns that
/// bracketed it adjacent, the rendered prompt can end on the same role the
/// journal opens with, and consecutive toolResults arrive as separate `user`
/// messages when a journal-only event splits their group.
///
/// Merging by concatenating content lists repairs every one of those, not just
/// the shape each guard was written for. Block order inside each message is
/// preserved and messages are joined in order, so a `cachePoint` still sits
/// after exactly the blocks it was marking. `_push_tool_result`'s grouping
/// becomes a special case of this.
function _merge_adjacent_roles(messages: Message[]) -> Message[] {
    let out: Message[] = [];
    for (let message in messages) {
        if let last: Message = out.at(out.length() - 1) {
            if (last.role == message.role) {
                for (let block in message.content) {
                    last.content.push(block);
                }
                continue;
            }
        }
        out.push(Message {
            role: message.role,
            content: message.content.concat([]),
        });
    }
    out
}

function converse_request(
    client: root.BedrockClient,
    input: ai.ModelTurnInput,
    preview: bool = false,
) -> ConverseRequest {
    let prompt = _lower_prompt(
        (input.prompt)(ai.internal.build_output_format(input.output_type)),
        client.default_cache_args(),
        preview = preview,
    );
    let system = prompt.system;
    if (client.cache_system_prompt && system.length() > 0) {
        system.push(SystemContentBlock.of_cache_point());
    }
    let messages = prompt.messages;
    let journal_messages = _lower_journal(
        ai.wire.degrade_tool_media(
            ai.wire.sanitize_for_client(input.journal, "aws-bedrock", client.model),
            ["image", "pdf", "video"],
        ),
        _supports_tool_result_status(client.model),
        preview = preview,
    );
    for (let message in journal_messages) {
        messages.push(message);
    }

    // Converse requires a non-empty message list whose first message is a
    // `user` one. Two shapes miss that; both mirror the Anthropic client
    // (`messages.baml:556-577`).
    let leading_role = messages.at(0)?.role ?? "";
    // (a) System-only, or assistant-first WITH system content: promote the
    //     system blocks into the leading user message rather than flattening
    //     an otherwise well-formed prompt.
    let folded = leading_role != "user" && system.length() > 0;
    // (b) Assistant-first with NO system content: nothing to promote, so
    //     synthesize the leading user turn the API insists on. Without this
    //     the request is a guaranteed ValidationException.
    let synthesized = messages.length() > 0 && leading_role != "user" && system.length() == 0;
    let wire_messages = _merge_adjacent_roles(if (folded) {
        [_system_as_user(system)].concat(messages)
    } else if (synthesized) {
        [
            Message {
                role: "user",
                content: [ContentBlock.of_text("(continue)")],
            },
        ]
        .concat(messages)
    } else {
        messages
    });
    if (wire_messages.length() == 0) {
        throw _reject(
            "the rendered prompt and journal produced no message content",
        );
    }
    let wire_system: SystemContentBlock[]? = if (folded || system.length() == 0) {
        null
    } else {
        system
    };

    ConverseRequest {
        messages: wire_messages,
        system: wire_system,
        inferenceConfig: _inference_config(client),
        toolConfig: _tool_config(input.toolbox, client.tool_choice, client.cache_tools),
        additionalModelRequestFields: client.additional_model_request_fields,
    }
}

function converse_url(
    client: root.BedrockClient,
    preview: bool = false,
    stream: bool = false,
) -> string {
    let path = converse_model_path(client.model, stream = stream);
    if let endpoint: string = client.resolved_endpoint_url() {
        let base = if (endpoint.ends_with("/")) {
            endpoint.slice(0, endpoint.length() - 1)
        } else {
            endpoint
        };
        return `${base}${path}`;
    }
    if let region: string = ai.wire.resolve_credential(client.region, null) {
        return `https://bedrock-runtime.${region}.amazonaws.com${path}`;
    }
    if (preview) {
        return `https://bedrock-runtime.preview-region.amazonaws.com${path}`;
    }
    let profile = ai.wire.resolve_credential(client.profile, null);
    let region = root.internal.resolve_region(null, profile);
    if let resolved: string = region {
        return `https://bedrock-runtime.${resolved}.amazonaws.com${path}`;
    }
    throw ai.errors.InvalidRequest {
        provider: "aws-bedrock",
        status_code: null,
        detail: `no AWS region: set the client's \`region\` option, AWS_REGION, AWS_DEFAULT_REGION, or a \`region\` key on the active profile (or set \`endpoint_url\` to bypass region resolution)${_unset_location_note(client)}`,
        raw_body: null,
    };
}

/// (internal) `base` with `extra` applied over it, header names lowercased so a user
/// override replaces the client's own header instead of duplicating it (SigV4
/// canonicalizes on the lowercased name).
function _merge_headers(
    base: map<string, string>,
    extra: map<string, string>?,
) -> map<string, string> {
    let out: map<string, string> = {};
    for (let (let name, let entry_value) in base.entries()) {
        let _ = out.set(name.to_lower_case(), entry_value);
    }
    match (extra) {
        null => null,
        let overrides: map<string, string> => {
            for (let (let name, let entry_value) in overrides.entries()) {
                let _ = out.set(name.to_lower_case(), entry_value);
            }
            null
        },
    };
    out
}

/// (internal) Query parameters are percent-encoded with the same unreserved set SigV4's
/// canonical query uses, so signing them round-trips.
function _apply_query(url: string, params: map<string, string>?) -> string {
    match (params) {
        null => url,
        let query: map<string, string> => {
            let pairs: string[] = [];
            for (let (let name, let entry_value) in query.entries()) {
                pairs.push(
                    `${encode_path_label(name)}=${encode_path_label(entry_value)}`,
                );
            }
            if (pairs.length() == 0) {
                url
            } else if (url.includes("?")) {
                `${url}&${pairs.join("&")}`
            } else {
                `${url}?${pairs.join("&")}`
            }
        },
    }
}

function build_request(
    client: root.BedrockClient,
    input: ai.ModelTurnInput,
    preview: bool = false,
    stream: bool = false,
) -> baml.http.Request {
    let body = _prune_nulls(
        baml.json.from(converse_request(client, input, preview = preview)),
    );
    let merged = ai.wire.merge_request_body(body, client.request_body);
    let accept = if (stream) {
        "application/vnd.amazon.eventstream"
    } else {
        "application/json"
    };
    baml.http.Request {
        method: "POST",
        url: _apply_query(
            converse_url(client, preview = preview, stream = stream),
            client.query_params,
        ),
        headers: _merge_headers(
            { "content-type": "application/json", "accept": accept },
            client.headers,
        ),
        body: baml.json.stringify(merged),
    }
}

function _unset_location_note(client: root.BedrockClient) -> string {
    ai.wire.unset_credentials_note({ "region": client.region, "profile": client.profile })
}

class StaticKeys {
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
}

/// (internal) The static credentials to sign with.
///
/// They are one identity, so they are all-or-nothing: when any of
/// `access_key_id`, `secret_access_key` and `session_token` reads a value, the
/// key pair must both read one. Otherwise the request fails naming what is
/// missing; it never falls through to the provider chain, which would sign as
/// whatever identity the environment holds. When none reads a value (an unset
/// `env.NAME`, or blank, counts as none), all are null and the provider chain
/// runs, so `env.AWS_ACCESS_KEY_ID`-style options also work where the chain
/// supplies credentials.
function _static_keys(client: root.BedrockClient) -> StaticKeys {
    let keys = StaticKeys {
        access_key_id: ai.wire.resolve_credential(client.access_key_id, null),
        secret_access_key: ai.wire.resolve_credential(client.secret_access_key, null),
        session_token: ai.wire.resolve_credential(client.session_token, null),
    };
    let has_key = keys.access_key_id != null;
    let has_secret = keys.secret_access_key != null;
    if (has_key == has_secret && (has_key || keys.session_token == null)) {
        return keys;
    }
    let missing: string[] = [];
    if (!has_key) {
        missing.push(_missing_option("access_key_id", client.access_key_id));
    }
    if (!has_secret) {
        missing.push(
            _missing_option("secret_access_key", client.secret_access_key),
        );
    }
    throw ai.errors.InvalidRequest {
        provider: "aws-bedrock",
        status_code: null,
        detail: `AWS static credentials are incomplete: ${missing.join(", ")}. Set access_key_id and secret_access_key together (and session_token for temporary credentials), or none of them to use the AWS provider chain.`,
        raw_body: null,
    };
}

function _missing_option(name: string, option: ai.Credential?) -> string {
    match (option) {
        let named: baml.env.Ref => `${name} (env.${named.name} is unset or blank)`,
        string => `${name} (blank)`,
        null => `${name} (not set)`,
    }
}

function sign(client: root.BedrockClient, request: baml.http.Request) -> baml.http.Request {
    let keys = _static_keys(client);
    root.internal.sign_request(request, root.internal.SignOptions {
        region: ai.wire.resolve_credential(client.region, null),
        profile: ai.wire.resolve_credential(client.profile, null),
        access_key_id: keys.access_key_id,
        secret_access_key: keys.secret_access_key,
        session_token: keys.session_token,
        service: "bedrock",
    }) catch_all (e) {
        // Signing fails when no credentials resolve, or when the credential
        // chain's own IO fails. Nothing was sent, so the failure is retry-safe
        // — but it is emphatically not a NetworkFailure, and a blanket
        // `UnknownError` would lose that.
        _ => {
            let message = match (e) {
                let io: baml.errors.Io => io.message,
                let access: baml.errors.AccessError => access.message,
                let parse: baml.errors.ParseError => parse.message,
            };
            throw ai.errors.InvalidRequest {
                provider: "aws-bedrock",
                status_code: null,
                detail: `AWS SigV4 signing failed: ${message}${_unset_location_note(client)}`,
                raw_body: null,
            };
        },
    }
}

class ReasoningText {
    text: string?,
    signature: string?,
}

class ReasoningContent {
    reasoningText: ReasoningText?,
    redactedContent: string?,
}

class ResponseToolUse {
    toolUseId: string?,
    name: string?,
    input: map<string, unknown>?,
}

class ResponseContentBlock {
    text: string?,
    toolUse: ResponseToolUse?,
    reasoningContent: ReasoningContent?,
}

class ResponseMessage {
    role: string?,
    content: ResponseContentBlock[]?,
}

class ConverseOutput {
    message: ResponseMessage?,
}

class ConverseUsage {
    inputTokens: int?,
    outputTokens: int?,
    totalTokens: int?,
    cacheReadInputTokens: int?,
    cacheWriteInputTokens: int?,
}

class ConverseMetrics {
    latencyMs: int?,
}

class ConverseResponse {
    output: ConverseOutput?,
    stopReason: string?,
    usage: ConverseUsage?,
    metrics: ConverseMetrics?,
    additionalModelResponseFields: baml.json.json?,
}

/// (internal) True for the two `stopReason` values that say the turn's own content is
/// unusable: `malformed_model_output` (the model emitted something the service
/// could not assemble into a message) and `malformed_tool_use` (it emitted a
/// tool call the service could not assemble into a `toolUse` block).
///
/// Neither is a successful stop reason: the provider explicitly reported
/// unusable generation. The response is delivered as ai.errors.ProviderError.
function _is_malformed_stop(raw: string) -> bool {
    raw == "malformed_model_output" || raw == "malformed_tool_use"
}

function stop_reason(raw: string) -> ai.content.StopReason {
    match (raw) {
        "tool_use" => ai.content.StopReason.ToolUse,
        // `model_context_window_exceeded`: prompt + output overflowed the
        // context window. Semantically the twin of `max_tokens` — the
        // generation was cut short, so it is emphatically not a clean answer.
        "max_tokens" | "model_context_window_exceeded" => ai.content.StopReason.MaxTokens,
        "content_filtered" | "guardrail_intervened" => ai.content.StopReason.Refused,
        // Unreachable from `parse_response`, which throws first. Kept
        // non-Complete so a direct caller of this mapper never reads a
        // malformed turn as a finished one.
        let r if _is_malformed_stop(r) => ai.content.StopReason.Refused,
        _ => ai.content.StopReason.Complete,
    }
}

function parse_response(response: ConverseResponse) -> ai.ModelTurn {
    if let raw: string = response.stopReason {
        if (_is_malformed_stop(raw)) {
            throw ai.errors.ProviderError {
                provider: "aws-bedrock",
                message: `the model could not produce a valid turn: ${raw}`,
                error_type: raw,
                error_code: null,
                raw_body: baml.json.stringify(response),
                status_code: null,
            };
        }
    }
    let message = response.output?.message;
    if (message == null) {
        throw ai.errors.InvalidResponse {
            provider: "aws-bedrock",
            message: "the Converse response is missing output.message",
            raw_body: baml.json.stringify(response),
            status_code: null,
        };
    }
    let content: ai.content.ModelBlock[] = [];
    let blocks: ResponseContentBlock[] = message.content ?? [];
    for (let block in blocks) {
        if let text: string = block.text {
            content.push(ai.content.Text { text: text });
            null
        } else if let use: ResponseToolUse = block.toolUse {
            let empty: map<string, unknown> = {};
            content.push(ai.content.ToolUse {
                id: use.toolUseId ?? "",
                name: use.name ?? "",
                args: use.input ?? empty,
            });
            null
        } else if let reasoning: ReasoningContent = block.reasoningContent {
            if let summary: string = reasoning.reasoningText?.text {
                content.push(ai.content.Reasoning { summary: summary });
                null
            } else {
                null
            };
            null
        } else {
            null
        };
    }

    let stop = match (response.stopReason) {
        null => ai.content.StopReason.Complete,
        let raw: string => stop_reason(raw),
    };

    ai.ModelTurn {
        calls: [],
        child_turns: [],
        content: content,
        stop_reason: stop,
    }
}

function converse_usage(usage: ConverseUsage?) -> ai.events.Usage? {
    match (usage) {
        null => null,
        let reported: ConverseUsage => {
            ai.events.Usage {
                // inputTokens excludes both cache counts.
                input_tokens: ai.internal.total_input_tokens(
                    reported.inputTokens,
                    reported.cacheReadInputTokens,
                    reported.cacheWriteInputTokens,
                ),
                output_tokens: reported.outputTokens,
                cached_input_tokens: reported.cacheReadInputTokens,
                // Converse reports no separate reasoning-token count; the
                // thinking tokens are already inside outputTokens.
                reasoning_tokens: null,
                cache_write_input_tokens: reported.cacheWriteInputTokens,
                uncached_input_tokens: reported.inputTokens,
            }
        },
    }
}

function invoke(client: root.BedrockClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    let request = ai.LlmTimeoutOptions._resolve(client.timeout)._apply(
        sign(client, build_request(client, input, preview = false)),
    );
    let sent = ai.wire.send_as_with_wire<ConverseResponse>(
        request,
        ai.events.ModelKey {
            provider: client.provider(),
            model: client.model,
        },
        capture_wire = client.capture_wire,
    );
    ai.internal.with_own_call(
        parse_response(sent.value),
        sent.call,
        converse_usage(sent.value.usage),
        client.model,
        null,
    )
}

class MessageStartEvent {
    role: string?,
}

class ToolUseBlockStart {
    toolUseId: string?,
    name: string?,
}

class ContentBlockStart {
    toolUse: ToolUseBlockStart?,
}

class ContentBlockStartEvent {
    start: ContentBlockStart?,
    contentBlockIndex: int?,
}

class ToolUseBlockDelta {
    input: string?,
}

class ReasoningContentBlockDelta {
    text: string?,
    redactedContent: string?,
    signature: string?,
}

class CitationSourceContentDelta {
    text: string?,
}

class DocumentCharLocation {
    documentIndex: int?,
    start: int?,
    end: int?,
}

class DocumentPageLocation {
    documentIndex: int?,
    start: int?,
    end: int?,
}

class DocumentChunkLocation {
    documentIndex: int?,
    start: int?,
    end: int?,
}

class CitationLocation {
    documentChar: DocumentCharLocation?,
    documentPage: DocumentPageLocation?,
    documentChunk: DocumentChunkLocation?,
}

class CitationsDelta {
    title: string?,
    sourceContent: CitationSourceContentDelta[]?,
    location: CitationLocation?,
}

class ContentBlockDelta {
    text: string?,
    toolUse: ToolUseBlockDelta?,
    reasoningContent: ReasoningContentBlockDelta?,
    citation: CitationsDelta?,
}

class ContentBlockDeltaEvent {
    delta: ContentBlockDelta?,
    contentBlockIndex: int?,
}

class ContentBlockStopEvent {
    contentBlockIndex: int?,
}

class MessageStopEvent {
    stopReason: string?,
    additionalModelResponseFields: baml.json.json?,
}

class ConverseStreamMetrics {
    latencyMs: int?,
}

class PerformanceConfiguration {
    latency: string?,
}

class ConverseStreamMetadataEvent {
    usage: ConverseUsage?,
    metrics: ConverseStreamMetrics?,
    trace: baml.json.json?,
    performanceConfig: PerformanceConfiguration?,
}

type ConverseStreamEvent = MessageStartEvent
    | ContentBlockStartEvent
    | ContentBlockDeltaEvent
    | ContentBlockStopEvent
    | MessageStopEvent
    | ConverseStreamMetadataEvent;

function decode_stream_event(event_type: string, data: string) -> ConverseStreamEvent? {
    match (event_type) {
        "messageStart" => baml.json.decode<MessageStartEvent>(data),
        "contentBlockStart" => baml.json.decode<ContentBlockStartEvent>(data),
        "contentBlockDelta" => baml.json.decode<ContentBlockDeltaEvent>(data),
        "contentBlockStop" => baml.json.decode<ContentBlockStopEvent>(data),
        "messageStop" => baml.json.decode<MessageStopEvent>(data),
        "metadata" => baml.json.decode<ConverseStreamMetadataEvent>(data),
        _ => null,
    }
}

class InternalServerException {
    message: string?,
}

class ModelStreamErrorException {
    message: string?,
    originalStatusCode: int?,
    originalMessage: string?,
}

class ValidationException {
    message: string?,
}

class ThrottlingException {
    message: string?,
}

class ServiceUnavailableException {
    message: string?,
}

function _stream_provider_error(kind: string, data: string) -> ai.errors.Failure {
    let body = baml.json.parse(data) catch_all (e) {
        let parse => {
            return ai.errors.InvalidResponse {
                provider: "aws-bedrock",
                message: parse.to_string(),
                raw_body: data,
                status_code: null,
            };
        },
    };
    ai.errors.ProviderError {
        provider: "aws-bedrock",
        message: baml.json.path_or<string>(body, ".message", kind),
        error_type: kind,
        error_code: null,
        raw_body: data,
        status_code: null,
    }
}

function decode_stream_batch(batch: string) -> ai.stream.Event[] {
    let out: ai.stream.Event[] = [];
    for (let raw in ai.stream.decode_sse_batch(batch)) {
        let name = raw.event ?? "";
        let data = raw.data ?? "";
        if (name.starts_with("exception:")) {
            let exception_type = name.slice(10, name.length());
            throw _stream_provider_error(exception_type, data);
        }
        if (name.starts_with("error:")) {
            // Unmodeled error frames carry a plain-text :error-message header,
            // unlike modeled exception frames with JSON payloads.
            throw ai.errors.ProviderError {
                provider: "aws-bedrock",
                message: data,
                error_type: name,
                error_code: name.slice(6, name.length()),
                raw_body: data,
                status_code: null,
            };
        }
        let decoded = decode_stream_event(name, data) catch_all (e) {
            let parse => {
                throw ai.errors.InvalidResponse {
                    provider: "aws-bedrock",
                    message: parse.to_string(),
                    raw_body: data,
                    status_code: null,
                };
            },
        };
        match (decoded) {
            let event: ContentBlockDeltaEvent => {
                if let text: string = event.delta?.text {
                    out.push(ai.stream.TextDelta { text: text });
                } else if (
                    (event.delta?.toolUse?.input ?? "") != ""
                        || (event.delta?.reasoningContent?.text ?? "") != ""
                ) {
                    // Tool input and reasoning are content with no TextDelta.
                    out.push(ai.stream.ContentSeen {});
                }
                null
            },
            let event: MessageStopEvent => {
                if let raw_stop: string = event.stopReason {
                    if (_is_malformed_stop(raw_stop)) {
                        throw ai.errors.ProviderError {
                            provider: "aws-bedrock",
                            message: `the model could not produce a valid turn: ${raw_stop}`,
                            error_type: raw_stop,
                            error_code: null,
                            raw_body: data,
                            status_code: null,
                        };
                    }
                    out.push(ai.stream.TurnMeta {
                        stop_reason: stop_reason(raw_stop),
                        usage: null,
                    });
                }
                null
            },
            let event: ConverseStreamMetadataEvent => {
                out.push(ai.stream.TurnMeta {
                    stop_reason: null,
                    usage: converse_usage(event.usage),
                });
                out.push(ai.stream.TurnDone {});
                null
            },
            _ => null,
        };
    }
    out
}

/// (internal) `send_sse` fails a non-2xx status itself ("SSE request failed
/// with status 403: …"). Route the status through the classifier the
/// non-streaming path uses, so a 4xx is never a retry-safe NetworkFailure.
function _stream_open_failure(error: baml.errors.Io | baml.errors.Timeout) -> never {
    match (error) {
        let timeout: baml.errors.Timeout => throw timeout,
        let io: baml.errors.Io => throw ai.wire.sse_failure("aws-bedrock", io),
    }
}

function invoke_stream(
    client: root.BedrockClient,
    input: ai.ModelTurnInput,
) -> ai.stream.TurnStream {
    let limits = ai.LlmTimeoutOptions._resolve(client.timeout);
    let request = limits._apply(sign(
        client,
        build_request(client, input, preview = false, stream = true),
    ));
    let started = baml.time.Instant.now();
    let sse = baml.http.send_sse(request) catch (e) {
        baml.errors.Io => _stream_open_failure(e),
        baml.errors.Timeout => _stream_open_failure(e),
    };
    // `metadata` is ConverseStream's explicit last event, decoded as TurnDone:
    // a connection that closes before it is a truncated turn, not a complete
    // one.
    let stream = ai.stream.TurnStream.from_sse(
        sse,
        (batch: string) -> {
            decode_stream_batch(batch) catch_all (e) {
                _ => throw ai.errors.normalize(e),
            }
        },
        require_terminal = "aws-bedrock",
        timeout_options = limits,
        dispatched = started,
    );
    let call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: client.provider(),
            model: client.model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: started,
            duration: null,
            ttft: null,
        },
        http_request: if (client.capture_wire) {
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
            status: sse.status_code,
            headers: sse.headers,
            body: null,
        },
        sse_responses: if (client.capture_wire) { [] } else { null },
    };
    stream._wire_call = call;
    stream._requested_model = client.model;
    stream._call_started = started;
    stream._ttft_from = baml.time.Instant.now();
    stream._capture_sse = client.capture_wire;
    stream
}
