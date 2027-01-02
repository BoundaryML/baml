// ---------------------------------------------------------------------------
// Request classes (https://ai.google.dev/api/generate-content#request-body).
//
// Every optional field is dropped from the wire body by `_gm_strip_nulls`
// before it is sent, which is what `#[serde(skip_serializing_if =
// "Option::is_none")]` did in the Rust builder: Gemini's `Part` is a union, so
// a part carrying `{"text": "hi", "inlineData": null}` is not the same request
// as one carrying `{"text": "hi"}`.

function _clone_unknown_map(m: map<string, unknown>) -> map<string, unknown> throws never {
    baml.internal.clone_unknown_map(m)
}

class GmInlineData {
    mimeType: string,
    data: string,
}

/// `mimeType` is optional: the URI forms the API resolves by itself (a YouTube
/// watch URL, a Files-API handle) carry no MIME type, and guessing one from the
/// URL's spelling puts a wrong type on the wire.
class GmFileData {
    mimeType: string?,
    fileUri: string,
}

/// Gemini has no tool-call ids: a call is correlated to its result by NAME.
class GmFunctionCall {
    name: string,
    args: map<string, unknown>,
}

/// `parts` carries the media a tool result produced (`inlineData` /
/// `fileData` parts only — text rides in `response`); omitted when empty.
class GmFunctionResponse {
    name: string,
    response: map<string, unknown>,
    parts: GmPart[]?,
}

/// One `Part` of a content. Exactly one payload field is set; the rest are
/// stripped before serialization.
///
/// `thoughtSignature` is the exception: it is a SIBLING of the payload field,
/// not a payload of its own. Gemini 3 issues one with every `functionCall` it
/// emits and REQUIRES it back when that call is replayed in `contents` — a
/// bare replayed `functionCall` is rejected with HTTP 400 ("Function call is
/// missing a thought_signature in functionCall parts"), which breaks every
/// multi-turn tool loop on the 3.x models. See `_gm_encode_call_id`.
class GmPart {
    text: string?,
    inlineData: GmInlineData?,
    fileData: GmFileData?,
    functionCall: GmFunctionCall?,
    functionResponse: GmFunctionResponse?,
    thoughtSignature: string?,

    function of_text(text: string) -> GmPart {
        GmPart {
            text: text,
            inlineData: null,
            fileData: null,
            functionCall: null,
            functionResponse: null,
            thoughtSignature: null,
        }
    }

    function of_inline_data(own data: GmInlineData) -> GmPart {
        GmPart {
            text: null,
            inlineData: own data,
            fileData: null,
            functionCall: null,
            functionResponse: null,
            thoughtSignature: null,
        }
    }

    function of_file_data(own data: GmFileData) -> GmPart {
        GmPart {
            text: null,
            inlineData: null,
            fileData: own data,
            functionCall: null,
            functionResponse: null,
            thoughtSignature: null,
        }
    }

    function of_function_call(own call: GmFunctionCall, signature: string?) -> GmPart {
        GmPart {
            text: null,
            inlineData: null,
            fileData: null,
            functionCall: own call,
            functionResponse: null,
            thoughtSignature: signature,
        }
    }

    function of_function_response(own response: GmFunctionResponse) -> GmPart {
        GmPart {
            text: null,
            inlineData: null,
            fileData: null,
            functionCall: null,
            functionResponse: own response,
            thoughtSignature: null,
        }
    }
}

/// A `Content`: one turn's parts plus its role. `systemInstruction` is a
/// Content with no role, hence the optional.
class GmContent {
    role: string?,
    parts: GmPart[],
}

/// `parametersJsonSchema` takes an unconstrained JSON Schema document (the
/// newer field; the legacy `parameters` accepts only the OpenAPI subset).
class GmFunctionDeclaration {
    name: string,
    description: string,
    parametersJsonSchema: map<string, unknown>,
}

class GmTool {
    functionDeclarations: GmFunctionDeclaration[],
}

class GmFunctionCallingConfig {
    mode: string,
}

class GmToolConfig {
    functionCallingConfig: GmFunctionCallingConfig,
}

class GmGenerationConfig {
    temperature: float?,
    maxOutputTokens: int?,
    topP: float?,
    topK: int?,
    stopSequences: string[]?,
    responseModalities: string[]?,
}

class GmGenerateContentRequest {
    contents: GmContent[],
    systemInstruction: GmContent?,
    tools: GmTool[]?,
    toolConfig: GmToolConfig?,
    generationConfig: GmGenerationConfig?,
    safetySettings: root.SafetySetting[]?,
}

class GmRespInlineData {
    mimeType: string?,
    data: string?,
}

class GmRespFileData {
    mimeType: string?,
    fileUri: string?,
}

class GmRespFunctionCall {
    name: string,
    args: map<string, unknown>?,
}

class GmRespPart {
    text: string?,
    // Gemini 2.5 thinking models tag their reasoning parts; the answer is the
    // untagged text.
    thought: bool?,
    thoughtSignature: string?,
    functionCall: GmRespFunctionCall?,
    inlineData: GmRespInlineData?,
    fileData: GmRespFileData?,
}

class GmRespContent {
    role: string?,
    parts: GmRespPart[]?,
}

class GmSafetyRating {
    category: string?,
    probability: string?,
    blocked: bool?,
}

class GmCandidate {
    content: GmRespContent?,
    finishReason: string?,
    finishMessage: string?,
    index: int?,
    safetyRatings: GmSafetyRating[]?,
}

class GmUsageMetadata {
    promptTokenCount: int?,
    candidatesTokenCount: int?,
    cachedContentTokenCount: int?,
    // Thinking tokens; Gemini reports them DISJOINTLY from candidatesTokenCount.
    thoughtsTokenCount: int?,
    toolUsePromptTokenCount: int?,
    totalTokenCount: int?,
}

class GmPromptFeedback {
    blockReason: string?,
    blockReasonMessage: string?,
    safetyRatings: GmSafetyRating[]?,
}

/// The `{"error": {...}}` document Google returns for a failed call. It arrives
/// with a non-2xx status on the unary path (where `ai.wire.send_as` classifies
/// it) and can also arrive as an SSE payload mid-stream.
class GmError {
    code: int?,
    message: string?,
    status: string?,
}

class GmResponse {
    candidates: GmCandidate[]?,
    usageMetadata: GmUsageMetadata?,
    promptFeedback: GmPromptFeedback?,
    modelVersion: string?,
    responseId: string?,
    error: GmError?,
}

/// (internal) Keys whose values are documents supplied by the caller or by reflection, not
/// wire fields we own: a `null` inside them is DATA (a JSON Schema default, a
/// tool argument) and must survive.
function _gm_is_opaque_key(key: string) -> bool {
    key == "args" || key == "response" || key == "parametersJsonSchema"
}

function _gm_strip_nulls(own value: baml.json.json, opaque: bool) -> baml.json.json {
    if (opaque) {
        return value;
    }
    match (own value) {
        own object: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            for (own (key, entry) in object.entries()) {
                match (entry) {
                    null => null,
                    _ => {
                        own _ = out.set(key, _gm_strip_nulls(own entry, _gm_is_opaque_key(key)));
                        null
                    },
                };
            }
            out
        },
        own items: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (own item in items) {
                out.push(_gm_strip_nulls(own item, false));
            }
            out
        },
        own other => other,
    }
}

/// (internal) A query-string component. There is no percent-encoder in the stdlib, so this
/// covers the characters that would otherwise change the URL's structure plus
/// the ones that are simply illegal in a query. Values that need more than this
/// (raw UTF-8, control characters) should be encoded by the caller.
function _gm_encode_query(value: string) -> string {
    value
        .replace_all("%", "%25")
        .replace_all(" ", "%20")
        .replace_all("\"", "%22")
        .replace_all("#", "%23")
        .replace_all("&", "%26")
        .replace_all("+", "%2B")
        .replace_all("/", "%2F")
        .replace_all("<", "%3C")
        .replace_all("=", "%3D")
        .replace_all(">", "%3E")
        .replace_all("?", "%3F")
}

function _gm_apply_query(url: string, params: map<string, string>?) -> string {
    if borrow items: map<string, string> = params {
        own out = url;
        for (own (name, entry_value) in items.entries()) {
            own separator = if (out.includes("?")) { "&" } else { "?" };
            out = `${out}${separator}${_gm_encode_query(name)}=${_gm_encode_query(entry_value)}`;
        }
        out
    } else {
        url
    }
}

/// (internal) Apply the caller's `headers` option over the provider defaults. Header names
/// are lower-cased, matching what the HTTP layer does on the wire. Auth headers
/// are set AFTER this, so a user header can never displace credentials.
function _gm_apply_headers(
    own headers: map<string, string>,
    extra: map<string, string>?,
) -> map<string, string> {
    if borrow items: map<string, string> = extra {
        for (own (name, entry_value) in items.entries()) {
            own _ = headers.set(name.to_lower_case(), entry_value);
        }
        headers
    } else {
        headers
    }
}

/// (internal) The typed `generationConfig`, or null when the client set none of its
/// fields — an empty object would still be a wire difference.
function _gm_generation_config(
    temperature: float?,
    max_output_tokens: int?,
    top_p: float?,
    top_k: int?,
    stop_sequences: string[]?,
    response_modalities: string[]?,
) -> GmGenerationConfig? {
    if (
        temperature == null
            && max_output_tokens == null
            && top_p == null
            && top_k == null
            && stop_sequences == null
            && response_modalities == null
    ) {
        null
    } else {
        GmGenerationConfig {
            temperature: temperature,
            maxOutputTokens: max_output_tokens,
            topP: top_p,
            topK: top_k,
            stopSequences: stop_sequences.clone(),
            responseModalities: response_modalities.clone(),
        }
    }
}

function _gm_media_url(media: baml.media.Media) -> string? {
    media.url()
}

/// (internal) URLs the API resolves SERVER-SIDE and that must therefore never be fetched
/// and inlined: `gs://` Cloud Storage objects (handled inside `resolve_media`
/// itself), Files-API handles, and YouTube videos — a documented `fileData`
/// input on both backends. Fetching a YouTube watch URL inlines the watch
/// PAGE's HTML as base64 "video", which is garbage on the wire.
function _gm_is_provider_uri(url: string) -> bool {
    url.starts_with("gs://")
        || url.includes("://generativelanguage.googleapis.com/v1beta/files/")
        || url.includes("://www.youtube.com/")
        || url.includes("://youtube.com/")
        || url.includes("://m.youtube.com/")
        || url.includes("://youtu.be/")
}

function _gm_mime_for_uri(url: string, mime: string) -> string? {
    if (url.starts_with("gs://")) {
        mime
    } else if (url.includes("youtu")) {
        null
    } else {
        mime
    }
}

function _gm_media_part(media: ai.MediaPart, fetch_url: bool, preview: bool = false) -> GmPart {
    own source = _gm_media_url(media);
    own passthrough = if own url: string = source {
        _gm_is_provider_uri(url)
    } else {
        false
    };
    own resolved = if (preview) {
        ai.wire.resolve_media_preview(media)
    } else {
        ai.wire.resolve_media(media, fetch_url && !passthrough)
    };
    if (preview && fetch_url && !passthrough && resolved.url != null) {
        throw ai.errors.PreviewUnsupported {
            provider: "google",
            detail: "the Gemini Developer API requires downloaded URL media bytes during request preview",
        };
    }
    if own url: string = resolved.url {
        GmPart.of_file_data(GmFileData {
            mimeType: _gm_mime_for_uri(url, resolved.mime_type),
            fileUri: url,
        })
    } else {
        GmPart.of_inline_data(GmInlineData {
            mimeType: resolved.mime_type,
            data: resolved.base64 ?? "",
        })
    }
}

/// One content block -> one `Part`. Gemini takes every media kind at every
/// position, so the table is all Accept and no position is passed:
///
///   position    | text   | image  | pdf    | audio  | video
///   system      | Accept | Accept | Accept | Accept | Accept
///   user        | Accept | Accept | Accept | Accept | Accept
///   assistant   | Accept | Accept | Accept | Accept | Accept
///   tool_result | Accept | Accept | Accept | Accept | Accept
///
/// A tool result's text goes in `functionResponse.response`; its media parts
/// go in `functionResponse.parts` (`lower_journal`).
function _lower_block(block: ai.content.Block, fetch_url: bool, preview: bool = false) -> GmPart {
    match (block) {
        borrow text: ai.content.Text => GmPart.of_text(text.text),
        borrow media: ai.content.Media => _gm_media_part(media.media, fetch_url, preview = preview),
    }
}

function _lower_blocks(
    blocks: ai.content.Block[],
    fetch_url: bool,
    preview: bool = false,
) -> GmPart[] {
    own parts: GmPart[] = [];
    for (borrow block in blocks) {
        parts.push(_lower_block(block, fetch_url, preview = preview));
    }
    parts
}

class Prompt {
    system_parts: GmPart[],
    contents: GmContent[],
}

function lower_prompt(prompt: ai.Prompt, fetch_url: bool = true, preview: bool = false) -> Prompt {
    own system_parts: GmPart[] = [];
    own contents: GmContent[] = [];
    for (borrow message in prompt.messages()) {
        own parts = _lower_blocks(ai.wire.prompt_blocks(message), fetch_url, preview = preview);
        if (message.role == "system") {
            for (own part in parts) {
                system_parts.push(own part);
            }
            null
        } else {
            own role = if (message.role == "assistant") {
                "model"
            } else {
                "user"
            };
            contents.push(GmContent {
                role: role,
                parts: own parts,
            });
            null
        };
    }
    Prompt {
        system_parts: own system_parts,
        contents: own contents,
    }
}

/// (internal) ---------------------------------------------------------------------------
/// Thought signatures (Gemini 3.x).
///
/// Gemini 3 returns a `thoughtSignature` on every `functionCall` part and
/// REJECTS the request (HTTP 400, "Function call is missing a thought_signature
/// in functionCall parts") when that call is replayed in `contents` without it.
/// Every multi-turn tool loop replays exactly that, so the signature has to
/// survive the round-trip through the journal — and the journal's
/// `ai.content.ToolUse` has only `id`, `name` and `args`, none of which is a
/// metadata slot.
///
/// The id is the one field this client OWNS: Gemini sends no call ids at all,
/// `parse` synthesizes them (`call_<seq>_<i>`), and they are opaque
/// correlation handles everywhere else (`ai.wire` documents id shape as "that
/// provider's business" and deliberately never rewrites them). So the signature
/// rides the id: `call_0_0~gts~<signature>`. It round-trips through
/// AssistantMessage -> ToolRequested -> ToolCompleted untouched, needs no shared
/// -file change, and is stripped back off at the one place that rebuilds the
/// wire part.
///
/// Signatures are base64, which cannot contain `~`, so the marker is
/// unambiguous; an id without it (another provider's journal, a journal written
/// before this existed, a 2.x model) simply yields no signature.
function _gm_sig_marker() -> string {
    "~gts~"
}

function _gm_encode_call_id(id: string, signature: string?) -> string {
    if own sig: string = signature {
        `${id}${_gm_sig_marker()}${sig}`
    } else {
        id
    }
}

function _gm_call_id_signature(id: string) -> string? {
    own marker = _gm_sig_marker();
    if own at: int = id.index_of(marker) {
        id.slice(at + marker.length(), id.length())
    } else {
        null
    }
}

/// ai.Journal -> generateContent `contents`. Only promptable events lower;
/// ai.RunStarted, ai.ToolRequested, ai.Usage, and ai.FinalProduced are journal-only.
/// Consecutive tool results merge into ONE user content of functionResponse
/// parts, matching how Gemini expects results for a multi-call turn. Gemini
/// correlates results by tool NAME, not id (`ai.wire.tool_name`).
function lower_journal(j: ai.Journal, fetch_url: bool, preview: bool = false) -> GmContent[] {
    own contents: GmContent[] = [];
    own pending: GmPart[] = [];
    for (borrow e in j.entries()) {
        match (e) {
            borrow u: ai.events.UserMessage => {
                if (pending.length() > 0) {
                    contents.push(GmContent {
                        role: "user",
                        parts: pending.take_all(),
                    });
                    null
                } else {
                    null
                };
                own parts = _lower_blocks(u.content, fetch_url, preview = preview);
                if (parts.length() > 0) {
                    contents.push(GmContent {
                        role: "user",
                        parts: own parts,
                    });
                }
                null
            },
            borrow a: ai.events.AssistantMessage => {
                if (pending.length() > 0) {
                    contents.push(GmContent {
                        role: "user",
                        parts: pending.take_all(),
                    });
                    null
                } else {
                    null
                };
                own parts: GmPart[] = [];
                for (borrow b in a.content) {
                    match (b) {
                        borrow content: ai.content.Block => {
                            parts.push(_lower_block(content, fetch_url, preview = preview));
                            null
                        },
                        borrow use: ai.content.ToolUse => {
                            parts.push(GmPart.of_function_call(
                                GmFunctionCall {
                                    name: use.name,
                                    args: _clone_unknown_map(use.args),
                                },
                                _gm_call_id_signature(use.id),
                            ));
                            null
                        },
                        // Reasoning replay needs the `thoughtSignature` Gemini
                        // issued with the thought, which ai.content.Reasoning
                        // does not carry: it lowers to nothing.
                        borrow r: ai.content.Reasoning => null,
                    };
                }
                if (parts.length() > 0) {
                    contents.push(GmContent {
                        role: "model",
                        parts: own parts,
                    });
                    null
                } else {
                    null
                };
                null
            },
            borrow c: ai.events.ToolCompleted => {
                own result = "";
                own media: GmPart[] = [];
                for (own part in _lower_blocks(c.content, fetch_url, preview = preview)) {
                    if own text: string = part.text {
                        result = `${result}${text}`;
                    } else {
                        media.push(own part);
                    }
                }
                own response: map<string, unknown> = {};
                own _ = response.set("result", result);
                own parts: GmPart[]? = if (media.length() > 0) { media } else { null };
                pending.push(GmPart.of_function_response(GmFunctionResponse {
                    name: ai.wire.tool_name(j, c.id) ?? "",
                    response: own response,
                    parts: own parts,
                }));
                null
            },
            borrow f: ai.events.ToolFailed => {
                own response: map<string, unknown> = {};
                own _ = response.set("error", f.message);
                pending.push(GmPart.of_function_response(GmFunctionResponse {
                    name: ai.wire.tool_name(j, f.id) ?? "",
                    response: own response,
                    parts: null,
                }));
                null
            },
            _ => null,
        };
    }
    if (pending.length() > 0) {
        contents.push(GmContent {
            role: "user",
            parts: own pending,
        });
        null
    } else {
        null
    };
    contents
}

/// ai.ModelTurnInput -> the serialized generateContent body.
///
/// The last step is always `ai.wire.merge_request_body`, so `request_body`
/// overrides everything the typed request built (and a null value in it DELETES
/// the key the client injected).
///
/// `fetch_url` is the backend's media strategy (see `_gm_media_part`): the
/// Developer API inlines http(s) media, Vertex passes the URL through.
function gemini_build_body(
    input: ai.ModelTurnInput,
    provider: string,
    requested_model: string,
    own generation_config: GmGenerationConfig?,
    safety_settings: root.SafetySetting[]?,
    request_body: baml.json.json?,
    fetch_url: bool = true,
    preview: bool = false,
) -> string {
    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    own Prompt { contents: own lowered_contents, system_parts } =
        lower_prompt(prompt, fetch_url = fetch_url, preview = preview);
    own contents = lowered_contents;
    own journal = ai.wire.sanitize_for_client(input.journal, provider, requested_model);
    for (own item in lower_journal(journal, fetch_url, preview = preview)) {
        contents.push(own item);
    }

    // Gemini requires `contents` to start with a user turn. In the unusual
    // system-only / assistant-first shape, move the system parts into a
    // leading user content instead of sending an invalid request; otherwise
    // keep the authored system role in `systemInstruction`.
    own system: GmContent? = null;
    own first_role = contents.at(0)?.role ?? "";
    if (first_role != "user" && system_parts.length() > 0) {
        own prefix: GmContent[] = [
            GmContent {
                role: "user",
                parts: own system_parts,
            },
        ];
        for (own item in contents.take_all()) {
            prefix.push(own item);
        }
        contents = prefix;
        null
    } else if (system_parts.length() > 0) {
        system = GmContent {
            role: null,
            parts: own system_parts,
        };
        null
    } else {
        null
    };

    // Gemini answers `contents: []` with an HTTP 400. Say so locally instead,
    // the way the Anthropic (`messages_request`) and Bedrock
    // (`converse_request`) clients do for the same shape.
    if (contents.length() == 0) {
        throw ai.errors.InvalidRequest {
            provider: "google",
            status_code: null,
            detail: "the rendered prompt and journal produced no message content",
            raw_body: null,
        };
    }

    own tools: GmTool[]? = null;
    own tool_config: GmToolConfig? = null;
    if (!input.toolbox.is_empty()) {
        own declarations: GmFunctionDeclaration[] = [];
        for (borrow t in input.toolbox.list()) {
            declarations.push(GmFunctionDeclaration {
                name: t.name,
                description: t.description,
                parametersJsonSchema: _clone_unknown_map(t.input_schema),
            });
        }
        tools = [
            GmTool {
                functionDeclarations: own declarations,
            },
        ];
        tool_config = GmToolConfig {
            functionCallingConfig: GmFunctionCallingConfig { mode: "AUTO" },
        };
        null
    } else {
        null
    };

    own request = GmGenerateContentRequest {
        contents: own contents,
        systemInstruction: own system,
        tools: own tools,
        toolConfig: own tool_config,
        generationConfig: own generation_config,
        safetySettings: safety_settings.clone(),
    };
    own base = _gm_strip_nulls(baml.json.from(request), false);
    baml.json.stringify(ai.wire.merge_request_body(base, request_body))
}

function gemini_method(stream: bool) -> string {
    if (stream) {
        ":streamGenerateContent?alt=sse"
    } else {
        ":generateContent"
    }
}

/// (internal) One base64 payload from an `inlineData` response part -> a media block. The
/// media kind follows the MIME type; `ai.content.Media.new` is the only
/// supported way to build one (a primitive media value is not assignable to a
/// baml.media.* field).
function _gm_output_media(mime: string, data: string) -> ai.content.Media {
    own value: image | audio | video | pdf = if (mime.starts_with("audio/")) {
        baml.media.Audio.from_base64(data, mime)
    } else if (mime.starts_with("video/")) {
        baml.media.Video.from_base64(data, mime)
    } else if (mime == "application/pdf") {
        baml.media.Pdf.from_base64(data, mime)
    } else {
        baml.media.Image.from_base64(data, mime)
    };
    ai.content.Media.new(own value)
}

/// (internal) The finish reasons that mean "the model refused / was blocked" rather than
/// "the model finished". Everything else is Complete (an unknown reason must
/// never masquerade as a refusal).
function _gm_is_blocked(finish: string) -> bool {
    finish == "SAFETY"
        || finish == "RECITATION"
        || finish == "PROHIBITED_CONTENT"
        || finish == "BLOCKLIST"
        || finish == "SPII"
        || finish == "IMAGE_SAFETY"
}

function _gm_usage(usage: GmUsageMetadata?) -> ai.events.Usage? {
    if borrow um: GmUsageMetadata = usage {
        ai.events.Usage {
            input_tokens: um.promptTokenCount,
            output_tokens: um.candidatesTokenCount,
            cached_input_tokens: um.cachedContentTokenCount,
            reasoning_tokens: um.thoughtsTokenCount,
            // promptTokenCount counts the cached share too.
            uncached_input_tokens: ai.internal
                .uncached_input_tokens(um.promptTokenCount, um.cachedContentTokenCount),
        }
    } else {
        null
    }
}

/// One decoded response -> canonical content blocks and a stop reason.
/// Gemini sends no call ids; synthesize `call_<seq>_<i>` from the journal
/// position and the call's index within the turn (plus the `thoughtSignature`
/// the call must be replayed with — see `_gm_encode_call_id`).
///
/// A document that carries no turn at all (`{}` from a broken proxy, an
/// `{"error": …}` body served with a 200) is a FAILURE, not an empty answer:
/// silently returning an empty Complete turn makes a `-> string` function
/// return "" as a success. `provider` names the backend in that failure.
function parse(resp: GmResponse, seq: int, provider: string = "google") -> ai.ModelTurn {
    // An error document that reached this far was served with a 2xx status
    // (`ai.wire.send_as` classifies the non-2xx case). Preserve this
    // in-band failure rather than reading a turn out of a body that has none.
    if borrow err: GmError = resp.error {
        throw ai.errors.ProviderError {
            provider: provider,
            message: err.message ?? "the Google request failed",
            error_type: err.status,
            error_code: if own code: int = err.code {
                code.to_string()
            } else {
                null
            },
            raw_body: baml.json.stringify(resp),
            status_code: null,
        };
    }
    own content: ai.content.ModelBlock[] = [];
    own has_call = false;
    own call_index = 0;
    own finish = resp.candidates?.at(0)?.finishReason ?? "";
    if borrow parts: GmRespPart[] = resp.candidates?.at(0)?.content?.parts {
        for (borrow p in parts) {
            if borrow fc: GmRespFunctionCall = p.functionCall {
                own args: map<string, unknown> = if borrow a: map<string, unknown> = fc.args {
                    _clone_unknown_map(a)
                } else {
                    {}
                };
                content.push(ai.content.ToolUse {
                    id: _gm_encode_call_id(`call_${seq}_${call_index}`, p.thoughtSignature),
                    name: fc.name,
                    args: own args,
                });
                call_index += 1;
                has_call = true;
                null
            } else if borrow inline: GmRespInlineData = p.inlineData {
                content.push(
                    _gm_output_media(inline.mimeType ?? "image/png", inline.data ?? ""),
                );
                null
            } else {
                if own t: string = p.text {
                    if (p.thought ?? false) {
                        content.push(ai.content.Reasoning { summary: t });
                        null
                    } else {
                        content.push(ai.content.Text { text: t });
                        null
                    }
                } else {
                    null
                }
            };
        }
    }
    own blocked = resp.promptFeedback?.blockReason != null;
    // Nothing decoded, nothing blocked, and no finish reason to explain it:
    // the response is not a turn. `{}`, `{"candidates":[]}` and a candidate
    // with no content all land here. A finishReason (STOP with empty parts,
    // MAX_TOKENS spent entirely on thinking) IS the provider explaining
    // itself, so those still return an empty turn.
    if (content.length() == 0 && finish == "" && !blocked) {
        throw ai.errors.InvalidResponse {
            provider: provider,
            message: "the response contained no model turn",
            raw_body: baml.json.stringify(resp),
            status_code: null,
        };
    }
    own stop = if (has_call) {
        ai.content.StopReason.ToolUse
    } else if (finish == "MAX_TOKENS") {
        ai.content.StopReason.MaxTokens
    } else if (blocked || _gm_is_blocked(finish)) {
        ai.content.StopReason.Refused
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

/// (internal) Route failures from the shared Google / Vertex stream opener. Timeout and
/// cancellation keep their typed control-flow meaning; only transport errors
/// enter the provider failure taxonomy.
function _gm_route_sse_open(
    provider: string,
    open: () -> baml.http.SseStream
        throws baml.errors.Io
            | baml.errors.Timeout
            | baml.errors.InvalidArgument
            | baml.panics.Cancelled,
) -> baml.http.SseStream {
    open() catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        own cancelled: baml.panics.Cancelled => throw cancelled,
        borrow io: baml.errors.Io => throw ai.wire.sse_failure(provider, io),
        own invalid: baml.errors.InvalidArgument => throw invalid,
    }
}

function _gm_open_sse(req: baml.http.Request, provider: string) -> baml.http.SseStream {
    _gm_route_sse_open(provider, () -> baml.http.SseStream { baml.http.send_sse(req) })
}

/// (internal) One SseStream batch -> provider-agnostic stream events.
///
/// Wire shape: each SSE `data:` payload is a GmResponse fragment; text deltas
/// ride in candidates[0].content.parts[].text, the last fragment carries
/// finishReason, and usageMetadata (cumulative) appears on fragments.
///
/// Termination: Gemini's SSE has no terminal sentinel — the fragment carrying
/// `finishReason` IS the end of the turn, and the connection then closes. That
/// fragment is decoded as `ai.stream.TurnDone`, which lets both stream call
/// sites pass `require_terminal`: a connection cut mid-answer then surfaces as
/// an `ai.errors.NetworkFailure` instead of a silently truncated Complete turn.
///
/// A `data:` payload that is not decodable is a failure too. Dropping it (what
/// this used to do) turns a cut or a proxy's error page into missing text that
/// no caller can see.
function _gm_decode_batch(batch: string, provider: string) -> ai.stream.Event[] {
    own out: ai.stream.Event[] = [];
    for (borrow raw in ai.stream.decode_sse_batch(batch)) {
        own payload = (raw.data ?? "").trim();
        // A comment/keep-alive carries no data; `[DONE]` is not Gemini's
        // spelling but a proxy in front of it may add one.
        if (payload == "" || payload == "[DONE]") {
            null
        } else {
            own resp: GmResponse = baml.json.decode<GmResponse>(payload) catch_all (e) {
                _ => {
                    throw ai.errors.InvalidResponse {
                        provider: provider,
                        message: e.to_string(),
                        raw_body: payload,
                        status_code: null,
                    };
                },
            };
            if borrow err: GmError = resp.error {
                throw ai.errors.ProviderError {
                    provider: provider,
                    message: err.message ?? "the Google stream failed",
                    error_type: err.status,
                    error_code: if own code: int = err.code {
                        code.to_string()
                    } else {
                        null
                    },
                    raw_body: payload,
                    status_code: null,
                };
            }
            if borrow parts: GmRespPart[] = resp.candidates?.at(0)?.content?.parts {
                for (borrow p in parts) {
                    if own t: string = p.text {
                        if (p.thought ?? false) {
                            if (t != "") {
                                out.push(ai.stream.ContentSeen {});
                            }
                            null
                        } else {
                            out.push(ai.stream.TextDelta { text: t });
                            null
                        }
                    } else if (
                        p.functionCall != null || p.inlineData != null || p.fileData != null
                    ) {
                        out.push(ai.stream.ContentSeen {});
                        null
                    } else {
                        null
                    };
                }
            }
            own finish = resp.candidates?.at(0)?.finishReason ?? "";
            own blocked = resp.promptFeedback?.blockReason != null;
            own stop: ai.content.StopReason? = if (finish == "MAX_TOKENS") {
                ai.content.StopReason.MaxTokens
            } else if (blocked || _gm_is_blocked(finish)) {
                ai.content.StopReason.Refused
            } else if (finish != "") {
                ai.content.StopReason.Complete
            } else {
                null
            };
            if (stop != null || resp.usageMetadata != null) {
                out.push(ai.stream.TurnMeta {
                    stop_reason: stop,
                    usage: _gm_usage(resp.usageMetadata),
                    resolved_model: resp.modelVersion,
                });
                null
            } else {
                null
            };
            // The stop reason arrived: this fragment ends the turn. Emitted
            // AFTER the TurnMeta above so the folded stop reason and the
            // cumulative usage on the same fragment are both seen first.
            if (stop != null) {
                out.push(ai.stream.TurnDone {});
                null
            } else {
                null
            };
            null
        };
    }
    out
}

function render(c: root.GeminiClient, input: ai.ModelTurnInput) -> baml.http.Request {
    _request(c, input, false, preview = false)
}

/// The request one `render` would send. URL media unsupported by the Gemini
/// Developer API is rejected before any download is attempted.
function preview(c: root.GeminiClient, input: ai.ModelTurnInput) -> baml.http.Request {
    _request(c, input, false, preview = true)
}

function _request(
    c: root.GeminiClient,
    input: ai.ModelTurnInput,
    stream: bool,
    preview: bool = false,
) -> baml.http.Request {
    own body = gemini_build_body(
        input,
        "google",
        c.model,
        _gm_generation_config(
            c.temperature,
            c.max_output_tokens,
            c.top_p,
            c.top_k,
            c.stop_sequences,
            c.response_modalities,
        ),
        c.safety_settings,
        c.request_body,
        preview = preview,
    );
    own base = c.resolved_base_url() ?? "https://generativelanguage.googleapis.com/v1beta";
    own url = _gm_apply_query(
        `${base}/models/${c.model}${gemini_method(stream)}`,
        c.query_params,
    );
    own headers: map<string, string> = { "content-type": "application/json" };
    own with_user = _gm_apply_headers(own headers, c.headers);
    if (!preview || with_user.get("x-goog-api-key") == null) {
        own api_key = if (preview) {
            "<PREVIEW>"
        } else {
            c.resolved_api_key()
        };
        own _ = with_user.set("x-goog-api-key", api_key);
    }
    baml.http.Request {
        method: "POST",
        url: url,
        headers: own with_user,
        body: body,
    }
}

function gemini_invoke(c: root.GeminiClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    // ai.Journal position before this turn commits; the ai.AssistantMessage
    // the runner appends will land at this index, so ids synthesized
    // from it are stable across re-renders.
    own seq = input.journal.entries().length();
    own req = ai.LlmTimeoutOptions._resolve(c.timeout)._apply(render(c, input));
    own sent = ai.wire.send_as_with_wire<GmResponse>(
        req,
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    ai.internal.with_own_call(
        parse(sent.value, seq),
        sent.call.clone(),
        _gm_usage(sent.value.usageMetadata),
        c.model,
        sent.value.modelVersion,
    )
}

function _decode_batch(batch: string) -> ai.stream.Event[] {
    _gm_decode_batch(batch, "google")
}

function gemini_invoke_stream(
    c: root.GeminiClient,
    input: ai.ModelTurnInput,
) -> ai.stream.TurnStream {
    own limits = ai.LlmTimeoutOptions._resolve(c.timeout);
    own req = limits._apply(_request(c, input, true));
    own started = baml.time.Instant.now();
    own sse = _gm_open_sse(req, "google");
    own sse_status = sse.status_code;
    own sse_headers = sse.headers.clone();
    own stream = ai.stream.TurnStream.from_sse(
        own sse,
        (batch: string) -> ai.stream.Event[] {
            _decode_batch(batch) catch_all (e) {
                _ => throw ai.errors.normalize(own e),
            }
        },
        require_terminal = "google",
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
