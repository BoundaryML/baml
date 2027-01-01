// `aws.BedrockClient` — the offline corpus for the native Bedrock Converse
// client, plus one env-gated `::live::` leaf.
//
// Coverage is split deliberately in two:
//
//   * REQUEST SHAPE goes through `aws.internal.build_request`, the unsigned
//     seam. That is the complete wire request (typed body -> JSON -> null
//     pruning -> `request_body` merge, plus user headers and query params);
//     only the SigV4 headers are added after it. Asserting there needs no
//     server and no credentials, so these cases are fully deterministic and
//     they are where the ported sys_llm `#[cfg(test)]` assertions live
//     (`crates/sys_llm/src/build_request/bedrock.rs:519-971` and
//     `forks/aws-bedrock/src/lib.rs:300-480`).
//   * THE FULL PATH (sign -> send -> parse -> `ai.errors`) goes through
//     `cl.invoke(...)` against `root.llm_mock.mock_json_serve` with
//     `endpoint_url` pointed at the mock and explicit static credentials, so
//     signing runs offline (explicit keys short-circuit the AWS provider
//     chain). Those cases assert that a signature was produced, not what it
//     is — the signature bytes are the Rust seam's own contract.
//
//   * STREAMING runs `invoke_stream` / `ai.stream.from_spec`
//     against `root.llm_mock.mock_eventstream_serve`, which serves real binary
//     `application/vnd.amazon.eventstream` frames (CRCs and all), so the native
//     frame decoder behind `baml.http.send_sse` is exercised end to end.
//
// Corpus rules (llm_mock/README.md §4): every case body is a top-level
// function, `test` blocks only assert, cross-namespace references are
// `root.`-absolute.

// ─── fixtures ────────────────────────────────────────────────────────────────

// The model id used everywhere below. A `:` in the id is the interesting part:
// it must be percent-encoded into the URL path, never sent in the body.
function _model() -> string {
    let id = "anthropic.claude-3-5-haiku-20241022-v1:0";
    id
}

function BedrockEcho_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockEcho",
        target_function: BedrockEcho,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("system")}Be terse.
        ${role("user")}${question}
    `,
    }
}

function BedrockEcho(question: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockEcho_spec(question = question).call(client = client, on_event = on_event)
}

// A leading literal keeps the media part at a known index: the rendered parts
// are ["Look at", <media>].
function BedrockVision_spec(picture: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockVision",
        target_function: BedrockVision,
        args: { "picture": picture },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}Look at ${picture}
    `,
    }
}

function BedrockVision(picture: image, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockVision_spec(picture = picture).call(client = client, on_event = on_event)
}

function BedrockClip_spec(clip: video) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockClip",
        target_function: BedrockClip,
        args: { "clip": clip },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}Look at ${clip}
    `,
    }
}

function BedrockClip(clip: video, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockClip_spec(clip = clip).call(client = client, on_event = on_event)
}

function BedrockListen_spec(clip: audio) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockListen",
        target_function: BedrockListen,
        args: { "clip": clip },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}Listen to ${clip}
    `,
    }
}

function BedrockListen(clip: audio, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockListen_spec(clip = clip).call(client = client, on_event = on_event)
}

// Assistant-first with NO system content: Converse rejects a message list that
// does not start with a user message, so the client must synthesize one.
function BedrockAssistantFirst_spec(hint: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockAssistantFirst",
        target_function: BedrockAssistantFirst,
        args: { "hint": hint },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("assistant")}${hint}
    `,
    }
}

function BedrockAssistantFirst(hint: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockAssistantFirst_spec(hint = hint).call(client = client, on_event = on_event)
}

// Assistant-first WITH system content: the system blocks are promoted into the
// leading user message instead of a synthesized placeholder.
function BedrockSystemThenAssistant_spec(hint: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockSystemThenAssistant",
        target_function: BedrockSystemThenAssistant,
        args: { "hint": hint },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("system")}Be terse.
        ${role("assistant")}${hint}
    `,
    }
}

function BedrockSystemThenAssistant(hint: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockSystemThenAssistant_spec(hint = hint).call(client = client, on_event = on_event)
}

// A user-only prompt: no system message, so the system/assistant-first
// fallback never fires.
function BedrockUserOnly_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockUserOnly",
        target_function: BedrockUserOnly,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}${question}
    `,
    }
}

function BedrockUserOnly(question: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockUserOnly_spec(question = question).call(client = client, on_event = on_event)
}

function _empty_journal() -> ai.Journal {
    let log: ai.events.Event[] = [];
    ai.Journal { log: log }
}

function _no_tools() -> ai.tools.Toolbox {
    let none: ai.tools.Tool[] = [];
    ai.tools.Toolbox.new(none)
}

// One toolbox with a hand-written JSON Schema, so the `inputSchema.json`
// passthrough can be asserted verbatim.
function _weather_tools() -> ai.tools.Toolbox {
    let properties: map<string, unknown> = { "city": { "type": "string" } };
    let schema: map<string, unknown> = {
        "type": "object",
        "properties": properties,
        "required": ["city"],
    };
    ai.tools.Toolbox.new(
        [
            ai.tools.raw_tool(
                "get_weather",
                "Look up the weather.",
                schema,
                (args: map<string, unknown>) -> { "sunny" },
            ),
        ],
    )
}

function _turn_input(
    spec: ai.FunctionSpec<string>,
    journal: ai.Journal,
    toolbox: ai.tools.Toolbox,
) -> ai.ModelTurnInput {
    ai.ModelTurnInput {
        prompt: spec.prompt_template,
        journal: journal,
        toolbox: toolbox,
        output_type: spec.output_type(),
    }
}

// A client aimed at `endpoint_url`, with the AWS documentation's example
// credentials so signing never touches the environment. `endpoint_url` takes
// the `ai.Credential?` union, so a literal or an `env.NAME` ref both fit.
function _client(endpoint_url: ai.Credential?) -> aws.BedrockClient {
    aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        access_key_id = "AKIAIOSFODNN7EXAMPLE",
        secret_access_key = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        endpoint_url = endpoint_url,
    )
}

// The body `build_request` would put on the wire, as parsed JSON.
function _body(client: aws.BedrockClient, input: ai.ModelTurnInput) -> json {
    baml.json.parse(aws.internal.build_request(client, input).body)
}

// Whether the serialized body mentions `key` at all.
//
// `baml.json.path_or` cannot express this: it returns the default both when a
// selector misses AND when the leaf does not coerce, so `path_or<string>(body,
// ".inferenceConfig", "ABSENT")` says "ABSENT" for a present object too. Every
// key asserted with this helper is distinctive enough that a substring match on
// the compact JSON is exact.
function _mentions(body: json, key: string) -> bool {
    baml.json.stringify(body).includes(`"${key}":`)
}

// The length of the array at `selector`, or -1 when it is not an array.
function _array_len(body: json, selector: string) -> int {
    match (baml.json.path<json>(body, selector)) {
        let items: baml.json.json[] => items.length(),
        _ => -1,
    }
}

// A turn's stop reason as text, so a success and a classified failure can share
// one string-valued expression under `catch_all`.
function _stop_label(turn: ai.ModelTurn) -> string {
    let label = `${turn.stop_reason}`;
    label
}

// The built request's URL, or the identity of the local rejection that stopped
// it. Every pre-send rejection in the client is one typed identity.
function _build_label(client: aws.BedrockClient, input: ai.ModelTurnInput) -> string {
    aws.internal.build_request(client, input).url catch_all (e) {
        _ => _failure_label(e),
    }
}

// A classified failure's identity, for the error-taxonomy cases.
function _failure_label(error: unknown) -> string {
    match (error) {
        let e: ai.errors.RateLimited => "RateLimited",
        let e: ai.errors.InvalidRequest => `InvalidRequest/${e.status_code ?? -1}`,
        let e: ai.errors.NetworkFailure => "NetworkFailure",
        let e: ai.errors.ParseFailed => "ParseFailed",
        let e: ai.errors.InvalidResponse => "InvalidResponse",
        let e: ai.errors.ProviderError => `ProviderError/${e.error_type ?? ""}`,
        _ => `other/${error.to_string()}`,
    }
}

// ─── 1. model-id path encoding ───────────────────────────────────────────────
//
// Ported from `forks/aws-bedrock/src/lib.rs:300-317` and
// `build_request/bedrock.rs:649-669`. `:` -> %3A and `/` -> %2F keep an ARN in
// a single path segment; `-`, `.`, `_` and `~` are never escaped.

function bedrock_model_path_encoding() -> string {
    let arn = "arn:aws:bedrock:us-west-2:123456789012:foundation-model/anthropic.claude-3-sonnet";
    [
        aws.internal.converse_model_path(_model()),
        aws.internal.converse_model_path(arn),
        aws.internal.converse_model_path("us.anthropic.claude-haiku-4-5-20251001-v1:0"),
        aws.internal.encode_path_label("a b~c_d.e-f"),
    ].join("\n")
}

test "bedrock_model_path_encoding" {
    let got = bedrock_model_path_encoding();
    assert.contains(got, "/model/anthropic.claude-3-5-haiku-20241022-v1%3A0/converse");
    assert.contains(
        got,
        "/model/arn%3Aaws%3Abedrock%3Aus-west-2%3A123456789012%3Afoundation-model%2Fanthropic.claude-3-sonnet/converse",
    );
    assert.contains(got, "/model/us.anthropic.claude-haiku-4-5-20251001-v1%3A0/converse");
    assert.contains(got, "a%20b~c_d.e-f")
}

// ─── 2. request shape: system + messages ─────────────────────────────────────
//
// `bedrock_system_and_user_text` + `bedrock_no_model_or_creds_in_body`
// (`build_request/bedrock.rs:519-535`, `:671-677`).

function bedrock_body_system_and_user() -> string {
    let input = _turn_input(BedrockEcho_spec("Hello"), _empty_journal(), _no_tools());
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".system[0].text").trim(),
        baml.json.path<string>(body, ".messages[0].role"),
        baml.json.path<string>(body, ".messages[0].content[0].text"),
        _array_len(body, ".messages").to_string(),
        // The model id and the credentials are NOT body fields.
        _mentions(body, "model").to_string(),
        _mentions(body, "modelId").to_string(),
        // Unset optionals are pruned, not sent as nulls.
        _mentions(body, "inferenceConfig").to_string(),
        _mentions(body, "toolConfig").to_string(),
        _mentions(body, "additionalModelRequestFields").to_string(),
    ].join("|")
}

test "bedrock_body_system_and_user" {
    assert.equal(
        bedrock_body_system_and_user(),
        "Be terse.|user|Hello|1|false|false|false|false|false",
    )
}

// The URL carries the model id and the region; the method and the two static
// headers match `build_request/bedrock.rs:53-58,614-627`.
function bedrock_request_url_and_headers() -> string {
    let input = _turn_input(BedrockEcho_spec("Hello"), _empty_journal(), _no_tools());
    let request = aws.internal.build_request(_client(null), input);
    [
        request.method,
        request.url,
        request.headers.get("content-type") ?? "",
        request.headers.get("accept") ?? "",
        request.headers.get("authorization") ?? "UNSIGNED",
    ].join("|")
}

test "bedrock_request_url_and_headers" {
    assert.equal(
        bedrock_request_url_and_headers(),
        "POST|https://bedrock-runtime.us-east-1.amazonaws.com/model/anthropic.claude-3-5-haiku-20241022-v1%3A0/converse|application/json|application/json|UNSIGNED",
    )
}

// `endpoint_url` replaces the regional host, with or without a trailing slash
// (`build_request/bedrock.rs:629-647`, `:900-918`).
function bedrock_endpoint_url_override() -> string {
    let input = _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools());
    let plain = aws.internal.build_request(_client("http://localhost:4566"), input).url;
    let slashed = aws.internal.build_request(_client("http://localhost:4566/"), input).url;
    // No region anywhere: the override must not need one
    // (`bedrock_endpoint_url_does_not_require_region`, :920-935).
    let regionless = aws.BedrockClient.new(model = _model(), endpoint_url = "http://localhost:4566");
    let third = aws.internal.build_request(regionless, input).url;
    [plain, slashed, third].join("|")
}

test "bedrock_endpoint_url_override" {
    let expected = "http://localhost:4566/model/anthropic.claude-3-5-haiku-20241022-v1%3A0/converse";
    assert.equal(bedrock_endpoint_url_override(), [expected, expected, expected].join("|"))
}

// `endpoint_url` takes the same `ai.Credential?` union every other client
// option does: a literal wins outright, and an `env.NAME` ref is read at
// REQUEST time — constructing with one that names an unset variable is fine,
// and resolves to null (build the regional host) rather than exploding.
function bedrock_endpoint_url_ref_resolves_at_request_time() -> string {
    let literal = _client("http://localhost:4566").resolved_endpoint_url() ?? "<null>";
    let unset = _client(env.BAML_TEST_BEDROCK_ENDPOINT_NEVER_SET).resolved_endpoint_url() ?? "<null>";
    let absent = _client(null).resolved_endpoint_url() ?? "<null>";
    [literal, unset, absent].join("|")
}

test "bedrock_endpoint_url_ref_resolves_at_request_time" {
    assert.equal(
        bedrock_endpoint_url_ref_resolves_at_request_time(),
        "http://localhost:4566|<null>|<null>",
    )
}

// Converse requires a message list that starts with a `user` message
// ("A conversation must start with a user message"), which two prompt shapes
// miss. With system content the system blocks are PROMOTED into the leading
// user message; without it a `(continue)` user turn is SYNTHESIZED — the same
// two fallbacks the native Anthropic client uses.
function bedrock_assistant_first_no_system() -> string {
    let input = _turn_input(BedrockAssistantFirst_spec("carry on"), _empty_journal(), _no_tools());
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".messages[0].role"),
        baml.json.path<string>(body, ".messages[0].content[0].text"),
        baml.json.path<string>(body, ".messages[1].role"),
        baml.json.path<string>(body, ".messages[1].content[0].text").trim(),
        _array_len(body, ".messages").to_string(),
        _mentions(body, "system").to_string(),
    ].join("|")
}

test "bedrock_assistant_first_no_system" {
    assert.equal(
        bedrock_assistant_first_no_system(),
        "user|(continue)|assistant|carry on|2|false",
    )
}

function bedrock_assistant_first_with_system() -> string {
    let input = _turn_input(
        BedrockSystemThenAssistant_spec("carry on"),
        _empty_journal(),
        _no_tools(),
    );
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".messages[0].role"),
        baml.json.path<string>(body, ".messages[0].content[0].text").trim(),
        baml.json.path<string>(body, ".messages[1].role"),
        _array_len(body, ".messages").to_string(),
        // the promoted blocks are NOT also sent as a top-level system array
        _mentions(body, "system").to_string(),
    ].join("|")
}

test "bedrock_assistant_first_with_system" {
    assert.equal(bedrock_assistant_first_with_system(), "user|Be terse.|assistant|2|false")
}

// ─── 3. inferenceConfig ──────────────────────────────────────────────────────
//
// `bedrock_inference_config` (`build_request/bedrock.rs:572-611`) plus the
// stop-sequence rule (only emitted when non-empty, `:381-385`).

function bedrock_inference_config() -> string {
    let cl = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        max_tokens = 500,
        temperature = 0.5,
        top_p = 0.75,
        stop_sequences = ["STOP"],
    );
    let body = _body(cl, _turn_input(BedrockUserOnly_spec("Hi"), _empty_journal(), _no_tools()));
    [
        baml.json.path<int>(body, ".inferenceConfig.maxTokens").to_string(),
        baml.json.path<float>(body, ".inferenceConfig.temperature").to_string(),
        baml.json.path<float>(body, ".inferenceConfig.topP").to_string(),
        baml.json.path<string>(body, ".inferenceConfig.stopSequences[0]"),
    ].join("|")
}

test "bedrock_inference_config" {
    assert.equal(bedrock_inference_config(), "500|0.5|0.75|STOP")
}

// An empty stop-sequence list leaves the key out, and a config with only one
// member still emits just that member.
function bedrock_inference_config_partial() -> string {
    let cl = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        temperature = 0.25,
        stop_sequences = [],
    );
    let body = _body(cl, _turn_input(BedrockUserOnly_spec("Hi"), _empty_journal(), _no_tools()));
    [
        baml.json.path<float>(body, ".inferenceConfig.temperature").to_string(),
        _mentions(body, "stopSequences").to_string(),
        _mentions(body, "maxTokens").to_string(),
        _mentions(body, "topP").to_string(),
    ].join("|")
}

test "bedrock_inference_config_partial" {
    assert.equal(bedrock_inference_config_partial(), "0.25|false|false|false")
}

// `max_tokens` is an i32 on the wire; a wider value is rejected before the
// request is built (`bedrock_max_tokens_overflow_rejected`, :937-971).
function bedrock_max_tokens_overflow_rejected() -> string {
    let cl = aws.BedrockClient.new(model = _model(), region = "us-east-1", max_tokens = 2147483648);
    let input = _turn_input(BedrockUserOnly_spec("Hi"), _empty_journal(), _no_tools());
    let label = aws.internal.build_request(cl, input).url catch_all (e) {
        _ => e.to_string(),
    };
    label
}

test "bedrock_max_tokens_overflow_rejected" {
    assert.contains(bedrock_max_tokens_overflow_rejected(), "out of the supported range")
}

// ─── 4. multi-turn conversation ──────────────────────────────────────────────
//
// `bedrock_multi_turn` (`build_request/bedrock.rs:550-570`): the journal
// replays as alternating user/assistant messages after the prompt.

function bedrock_multi_turn() -> string {
    let log: ai.events.Event[] = [
        ai.events.AssistantMessage {
            content: [ai.content.Text { text: "4" }],
            resolved_model: ai.events.ModelKey { provider: "aws-bedrock", model: _model() },
            requested_model: _model(),
        },
        ai.events.UserMessage.new("And 3+3?"),
    ];
    let journal = ai.Journal { log: log };
    let body = _body(_client(null), _turn_input(BedrockEcho_spec("What is 2+2?"), journal, _no_tools()));
    [
        baml.json.path<string>(body, ".messages[0].role"),
        baml.json.path<string>(body, ".messages[0].content[0].text"),
        baml.json.path<string>(body, ".messages[1].role"),
        baml.json.path<string>(body, ".messages[1].content[0].text"),
        baml.json.path<string>(body, ".messages[2].role"),
        baml.json.path<string>(body, ".messages[2].content[0].text"),
    ].join("|")
}

test "bedrock_multi_turn" {
    assert.equal(bedrock_multi_turn(), "user|What is 2+2?|assistant|4|user|And 3+3?")
}

// An assistant turn that lowers to NOTHING is dropped, not sent as
// `content: []` — Converse answers that shape with a ValidationException.
//
// A reasoning-only turn is exactly it: `_lower_journal` drops `Reasoning`
// (Converse replays reasoning only with the provider's opaque signature, which
// `ai.content.Reasoning` cannot reproduce) and drops `Media`. Nothing upstream
// removes the turn either — `ai.wire.sanitize_for_client` KEEPS reasoning whose
// `client_id` matches, which is why the journal below uses this client's own
// id.
//
// Dropping it leaves the prompt's user turn adjacent to the journal's user
// turn, and Converse rejects two consecutive `user` messages just as firmly as
// an empty one. `_merge_adjacent_roles` folds them into ONE user message
// carrying both text blocks in order.
function bedrock_reasoning_only_turn_is_dropped() -> string {
    let log: ai.events.Event[] = [
        ai.events.AssistantMessage {
            content: [ai.content.Reasoning { summary: "thinking about it" }],
            resolved_model: ai.events.ModelKey { provider: "aws-bedrock", model: _model() },
            requested_model: _model(),
        },
        ai.events.UserMessage.new("And 3+3?"),
    ];
    let journal = ai.Journal { log: log };
    let body = _body(_client(null), _turn_input(BedrockEcho_spec("What is 2+2?"), journal, _no_tools()));
    [
        `messages=${_array_len(body, ".messages")}`,
        baml.json.path<string>(body, ".messages[0].role"),
        `blocks=${_array_len(body, ".messages[0].content")}`,
        baml.json.path<string>(body, ".messages[0].content[0].text"),
        baml.json.path<string>(body, ".messages[0].content[1].text"),
    ].join("|")
}

test "bedrock_reasoning_only_turn_is_dropped" {
    assert.equal(
        bedrock_reasoning_only_turn_is_dropped(),
        "messages=1|user|blocks=2|What is 2+2?|And 3+3?",
    )
}

// The same drop, mid-conversation. `converse_request`'s leading-role repair
// only fixes an assistant-FIRST list, so before the merge a reasoning-only
// turn between two user turns shipped `user, assistant, user, user` — a
// ValidationException on an ordinary replay. Roles must alternate strictly,
// with the two orphaned user payloads carried in one message.
function bedrock_reasoning_only_turn_mid_conversation() -> string {
    let log: ai.events.Event[] = [
        ai.events.AssistantMessage {
            content: [ai.content.Text { text: "4" }],
            resolved_model: ai.events.ModelKey { provider: "aws-bedrock", model: _model() },
            requested_model: _model(),
        },
        ai.events.UserMessage.new("And 3+3?"),
        ai.events.AssistantMessage {
            content: [ai.content.Reasoning { summary: "thinking about it" }],
            resolved_model: ai.events.ModelKey { provider: "aws-bedrock", model: _model() },
            requested_model: _model(),
        },
        ai.events.UserMessage.new("And 4+4?"),
    ];
    let journal = ai.Journal { log: log };
    let body = _body(_client(null), _turn_input(BedrockEcho_spec("What is 2+2?"), journal, _no_tools()));
    [
        `messages=${_array_len(body, ".messages")}`,
        baml.json.path<string>(body, ".messages[0].role"),
        baml.json.path<string>(body, ".messages[1].role"),
        baml.json.path<string>(body, ".messages[2].role"),
        `blocks=${_array_len(body, ".messages[2].content")}`,
        baml.json.path<string>(body, ".messages[2].content[0].text"),
        baml.json.path<string>(body, ".messages[2].content[1].text"),
    ].join("|")
}

test "bedrock_reasoning_only_turn_mid_conversation" {
    assert.equal(
        bedrock_reasoning_only_turn_mid_conversation(),
        "messages=3|user|assistant|user|blocks=2|And 3+3?|And 4+4?",
    )
}

// The same guard on the PROMPT side. A rendered prompt emits blank text parts
// around media as a matter of course (the newline and indentation that follow
// `${picture}` in `BedrockVision`), and Converse rejects an empty `text`
// member — so a blank part must produce no block at all rather than
// `{"text":""}`. Exactly the two blocks that carry something survive.
function bedrock_blank_prompt_parts_are_dropped() -> json {
    let picture = baml.media.Image.from_base64("SGVsbG8=", "image/png");
    let input = _turn_input(BedrockVision_spec(picture), _empty_journal(), _no_tools());
    _body(_client(null), input)
}

test "bedrock_blank_prompt_parts_are_dropped" {
    // The whole body: exactly two blocks, and no `{"text":""}` anywhere.
    assert.equal(
        bedrock_blank_prompt_parts_are_dropped(),
        {
            "messages": [
                {
                    "role": "user",
                    "content": [
                        { "text": "Look at" },
                        { "image": { "format": "png", "source": { "bytes": "SGVsbG8=" } } },
                    ],
                },
            ],
        },
    )
}

// ─── 5. toolConfig (NET-NEW — neither sys_llm nor the engine sent one) ────────

function bedrock_tool_config() -> string {
    let input = _turn_input(BedrockUserOnly_spec("weather?"), _empty_journal(), _weather_tools());
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".toolConfig.tools[0].toolSpec.name"),
        baml.json.path<string>(body, ".toolConfig.tools[0].toolSpec.description"),
        baml.json.path<string>(body, ".toolConfig.tools[0].toolSpec.inputSchema.json.type"),
        baml.json.path<string>(body, ".toolConfig.tools[0].toolSpec.inputSchema.json.properties.city.type"),
        baml.json.path<string>(body, ".toolConfig.tools[0].toolSpec.inputSchema.json.required[0]"),
        // toolChoice is omitted unless asked for: it is optional in the API and
        // several Bedrock model families reject the field outright.
        _mentions(body, "toolChoice").to_string(),
    ].join("|")
}

test "bedrock_tool_config" {
    assert.equal(
        bedrock_tool_config(),
        "get_weather|Look up the weather.|object|string|city|false",
    )
}

// The three `toolChoice` shapes. `auto` and `any` are empty objects on the
// wire, so these compare the whole `toolChoice` value.
function bedrock_tool_choice_modes() -> json {
    let auto = aws.BedrockClient.new(model = _model(), region = "us-east-1", tool_choice = "auto");
    let any = aws.BedrockClient.new(model = _model(), region = "us-east-1", tool_choice = "any");
    let named = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        tool_choice = "get_weather",
    );
    let input = _turn_input(BedrockUserOnly_spec("weather?"), _empty_journal(), _weather_tools());
    [
        baml.json.path<json>(_body(auto, input), ".toolConfig.toolChoice"),
        baml.json.path<json>(_body(any, input), ".toolConfig.toolChoice"),
        baml.json.path<json>(_body(named, input), ".toolConfig.toolChoice"),
    ]
}

test "bedrock_tool_choice_modes" {
    let expected: json = [{ "auto": {} }, { "any": {} }, { "tool": { "name": "get_weather" } }];
    assert.equal(bedrock_tool_choice_modes(), expected)
}

// A toolbox is only sent when it is non-empty.
function bedrock_no_tool_config_without_tools() -> bool {
    let input = _turn_input(BedrockUserOnly_spec("hi"), _empty_journal(), _no_tools());
    _mentions(_body(_client(null), input), "toolConfig")
}

test "bedrock_no_tool_config_without_tools" {
    assert.is_true(!bedrock_no_tool_config_without_tools())
}

// ─── 6. tool replay through the journal (NET-NEW) ────────────────────────────
//
// Converse wants `toolResult` blocks in a user message that follows the
// assistant message holding the matching `toolUse`, and consecutive results in
// ONE user message.

function bedrock_tool_replay() -> string {
    let args: map<string, unknown> = { "city": "SF" };
    let log: ai.events.Event[] = [
        ai.events.UserMessage.new("weather in SF and NY?"),
        ai.events.AssistantMessage {
            content: [
                ai.content.ToolUse { id: "tu_1", name: "get_weather", args: args },
                ai.content.ToolUse { id: "tu_2", name: "get_weather", args: args },
            ],
            resolved_model: ai.events.ModelKey { provider: "aws-bedrock", model: _model() },
            requested_model: _model(),
        },
        ai.events.ToolCompleted.new("tu_1", "sunny"),
        ai.events.ToolFailed { id: "tu_2", message: "upstream down" },
    ];
    let journal = ai.Journal { log: log };
    let body = _body(_client(null), _turn_input(BedrockUserOnly_spec("go"), journal, _weather_tools()));
    [
        baml.json.path<string>(body, ".messages[1].content[0].toolUse.toolUseId"),
        baml.json.path<string>(body, ".messages[1].content[0].toolUse.name"),
        baml.json.path<string>(body, ".messages[1].content[0].toolUse.input.city"),
        // both results land in ONE user message, in order
        baml.json.path<string>(body, ".messages[2].role"),
        baml.json.path<string>(body, ".messages[2].content[0].toolResult.toolUseId"),
        baml.json.path<string>(body, ".messages[2].content[0].toolResult.content[0].text"),
        baml.json.path<string>(body, ".messages[2].content[0].toolResult.status"),
        baml.json.path<string>(body, ".messages[2].content[1].toolResult.toolUseId"),
        baml.json.path<string>(body, ".messages[2].content[1].toolResult.status"),
        // The prompt's user turn and the journal's user turn are the same role
        // back to back, so they merge: ONE user message with both texts, then
        // assistant, then ONE grouped tool-result user. Roles alternate.
        _array_len(body, ".messages").to_string(),
        _array_len(body, ".messages[0].content").to_string(),
        _array_len(body, ".messages[2].content").to_string(),
    ].join("|")
}

test "bedrock_tool_replay" {
    assert.equal(
        bedrock_tool_replay(),
        "tu_1|get_weather|SF|user|tu_1|sunny|success|tu_2|error|3|2|2",
    )
}

// The MODEL authored the tool arguments, so a `null` in them is DATA, not an
// unset wire member. Request-level null pruning must copy `toolUse.input`
// verbatim — otherwise a tool schema with nullable parameters sees its explicit
// nulls vanish from the replayed history on every turn.
function bedrock_tool_replay_null_arg() -> json {
    let args: map<string, unknown> = { "city": "SF", "filter": null };
    let log: ai.events.Event[] = [
        ai.events.AssistantMessage {
            content: [ai.content.ToolUse { id: "tu_1", name: "get_weather", args: args }],
            resolved_model: ai.events.ModelKey { provider: "aws-bedrock", model: _model() },
            requested_model: _model(),
        },
        ai.events.ToolCompleted.new("tu_1", "sunny"),
    ];
    let journal = ai.Journal { log: log };
    let body = _body(_client(null), _turn_input(BedrockUserOnly_spec("go"), journal, _weather_tools()));
    baml.json.path<json>(body, ".messages[1].content[0].toolUse.input")
}

// The same holds for an unset field of a class instance inside the arguments.
class BedrockToolFilter {
    kind: string,
    limit: int?,
}

function bedrock_tool_replay_class_arg() -> json {
    let args: map<string, unknown> = {
        "filter": BedrockToolFilter {
            kind: "recent",
            limit: null,
        },
    };
    let log: ai.events.Event[] = [
        ai.events.AssistantMessage {
            content: [
                ai.content.ToolUse {
                    id: "tu_1",
                    name: "get_weather",
                    args: args,
                },
            ],
            resolved_model: ai.events.ModelKey {
                provider: "aws-bedrock",
                model: _model(),
            },
            requested_model: _model(),
        },
        ai.events.ToolCompleted.new("tu_1", "sunny"),
    ];
    let journal = ai.Journal { log: log };
    let body = _body(
        _client(null),
        _turn_input(BedrockUserOnly_spec("go"), journal, _weather_tools()),
    );
    baml.json.path<json>(body, ".messages[1].content[0].toolUse.input")
}

test "bedrock_tool_replay_class_arg" {
    let expected: json = { "filter": { "kind": "recent", "limit": null } };
    assert.equal(bedrock_tool_replay_class_arg(), expected)
}

test "bedrock_tool_replay_null_arg" {
    let expected: json = { "city": "SF", "filter": null };
    assert.equal(bedrock_tool_replay_null_arg(), expected)
}

// `ToolResultBlock.status` "is only supported by Amazon Nova and Anthropic
// Claude 3 and 4 models", so it is gated on the model id rather than sent to
// every family. An unrecognized model omits it; the result text still carries
// the error message.
function _replay_status(model: string) -> string {
    let cl = aws.BedrockClient.new(model = model, region = "us-east-1");
    let no_args: map<string, unknown> = { };
    let log: ai.events.Event[] = [
        ai.events.AssistantMessage {
            content: [ai.content.ToolUse { id: "tu_1", name: "get_weather", args: no_args }],
            resolved_model: ai.events.ModelKey { provider: "aws-bedrock", model: cl.model },
            requested_model: cl.model,
        },
        ai.events.ToolFailed { id: "tu_1", message: "upstream down" },
    ];
    let journal = ai.Journal { log: log };
    let body = _body(cl, _turn_input(BedrockUserOnly_spec("go"), journal, _weather_tools()));
    baml.json.path_or<string>(body, ".messages[2].content[0].toolResult.status", "ABSENT")
}

function bedrock_tool_result_status_gating() -> string {
    [
        _replay_status(_model()),
        _replay_status("us.amazon.nova-lite-v1:0"),
        _replay_status(
            "arn:aws:bedrock:us-west-2:123456789012:foundation-model/anthropic.claude-sonnet-4-5",
        ),
        _replay_status("mistral.mistral-large-2407-v1:0"),
        _replay_status("meta.llama3-1-70b-instruct-v1:0"),
    ].join("|")
}

test "bedrock_tool_result_status_gating" {
    assert.equal(
        bedrock_tool_result_status_gating(),
        "error|error|error|ABSENT|ABSENT",
    )
}

// ─── 7. cache points ─────────────────────────────────────────────────────────
//
// The engine emits `{"cachePoint":{"type":"default"}}`; sys_llm dropped the
// feature entirely (research G4). Restored here as two client options, for the
// two positions a prompt cannot mark itself (the tool list) or that are common
// enough to want a switch (the end of the system prompt).

function bedrock_cache_points() -> string {
    let cl = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        cache_system_prompt = true,
        cache_tools = true,
    );
    let body = _body(cl, _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _weather_tools()));
    [
        baml.json.path<string>(body, ".system[1].cachePoint.type"),
        baml.json.path<string>(body, ".toolConfig.tools[1].cachePoint.type"),
        // the cachePoint entry is a bare union member: no toolSpec beside it
        baml.json.path_or<string>(body, ".toolConfig.tools[1].toolSpec.name", "ABSENT"),
        _array_len(body, ".toolConfig.tools").to_string(),
        _array_len(body, ".system").to_string(),
    ].join("|")
}

test "bedrock_cache_points" {
    assert.equal(bedrock_cache_points(), "default|default|ABSENT|2|2")
}

// ─── 7b. cache delimiters: `${cache(args = args)}` ──────────────────────────────────
//
// A `${cache(args = args)}` in the prompt becomes one `cachePoint` block at the
// position it was written, and `args` is the block's value, as written.

// A cached system prompt.
function BedrockCachedSystem_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCachedSystem",
        target_function: BedrockCachedSystem,
        args: { "name": name },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("system")}
        You greet people.
        ${cache(args = { "type": "default" })}
        ${role("user")}
        Greet ${name}.
    `,
    }
}

function BedrockCachedSystem(name: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCachedSystem_spec(name = name).call(client = client, on_event = on_event)
}

// A stable prefix and a variable suffix inside one user turn.
function BedrockCachedPrefix_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCachedPrefix",
        target_function: BedrockCachedPrefix,
        args: { "name": name },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("system")}
        You greet people.
        ${role("user")}
        Long stable reference document.
        ${cache(args = { "type": "default" })}
        Greet ${name}.
    `,
    }
}

function BedrockCachedPrefix(name: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCachedPrefix_spec(name = name).call(client = client, on_event = on_event)
}

// A marked message with three parts before the delimiter, and a TTL.
function BedrockCachedMedia_spec(picture: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCachedMedia",
        target_function: BedrockCachedMedia,
        args: { "picture": picture },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Before image.
        ${picture}
        After image.
        ${cache(args = { "type": "default", "ttl": "1h" })}
        Describe it.
    `,
    }
}

function BedrockCachedMedia(picture: image, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCachedMedia_spec(picture = picture).call(client = client, on_event = on_event)
}

function _cached_body(spec: ai.FunctionSpec<string>) -> json {
    let cl = aws.BedrockClient.new(model = _model(), region = "us-east-1");
    _body(cl, _turn_input(spec, _empty_journal(), _no_tools()))
}

test "bedrock_cache_delimiter_system" {
    let body = _cached_body(BedrockCachedSystem_spec("Ada"));
    let system: json = [{ "text": "You greet people." }, { "cachePoint": { "type": "default" } }];
    let messages: json = [{ "role": "user", "content": [{ "text": "Greet Ada." }] }];
    assert.equal(baml.json.path<json>(body, ".system"), system);
    assert.equal(baml.json.path<json>(body, ".messages"), messages)
}

// The text on either side of the delimiter is two blocks, each trimmed where it
// faces the checkpoint — the blocks v0 sent for the same breakpoint.
test "bedrock_cache_delimiter_mid_turn" {
    let body = _cached_body(BedrockCachedPrefix_spec("Ada"));
    let system: json = [{ "text": "You greet people." }];
    let messages: json = [
        {
            "role": "user",
            "content": [
                { "text": "Long stable reference document." },
                { "cachePoint": { "type": "default" } },
                { "text": "Greet Ada." },
            ],
        },
    ];
    assert.equal(baml.json.path<json>(body, ".system"), system);
    assert.equal(baml.json.path<json>(body, ".messages"), messages)
}

// One logical breakpoint is ONE cachePoint, however many parts precede it, and
// `ttl` reaches the wire.
test "bedrock_cache_delimiter_media_ttl" {
    let picture = baml.media.Image.from_base64("SGVsbG8=", "image/png");
    let body = _cached_body(BedrockCachedMedia_spec(picture));
    let checkpoint: json = { "cachePoint": { "type": "default", "ttl": "1h" } };
    assert.equal(_array_len(body, ".messages[0].content"), 5);
    assert.equal(baml.json.path<string>(body, ".messages[0].content[0].text"), "Before image.");
    assert.equal(baml.json.path<string>(body, ".messages[0].content[1].image.format"), "png");
    assert.equal(baml.json.path<string>(body, ".messages[0].content[2].text"), "After image.");
    assert.equal(baml.json.path<json>(body, ".messages[0].content[3]"), checkpoint);
    assert.equal(baml.json.path<string>(body, ".messages[0].content[4].text"), "Describe it.")
}

// A non-null `args` is not checked, defaulted or rewritten: a null member, a
// nested value and a non-object all go on the wire as written.
function BedrockCacheArgs_spec(args: json) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCacheArgs",
        target_function: BedrockCacheArgs,
        args: { "args": args },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Stable.
        ${cache(args = args)}
        Variable.
    `,
    }
}

function BedrockCacheArgs(args: json, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCacheArgs_spec(args = args).call(client = client, on_event = on_event)
}

function _cache_args_block(args: json) -> json {
    let body = _cached_body(BedrockCacheArgs_spec(args));
    baml.json.path<json>(body, ".messages[0].content[1]")
}

test "bedrock_cache_delimiter_args_as_written" {
    let object_args: json = { "ttl": "1h", "type": "default", "extra": { "keep": null } };
    let object_block: json = { "cachePoint": { "ttl": "1h", "type": "default", "extra": { "keep": null } } };
    assert.equal(_cache_args_block(object_args), object_block);

    let empty_args: json = {};
    let empty_block: json = { "cachePoint": {} };
    assert.equal(_cache_args_block(empty_args), empty_block);

    let string_block: json = { "cachePoint": "1h" };
    assert.equal(_cache_args_block("1h"), string_block)
}

// Where a delimiter produces NO block: before any content of its message, and
// right after another cachePoint.
function BedrockCacheLeading_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCacheLeading",
        target_function: BedrockCacheLeading,
        args: { "name": name },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("system")}
        ${cache(args = { "type": "default" })}
        You greet people.
        ${role("user")}
        ${cache(args = { "type": "default" })}
        Greet ${name}.
    `,
    }
}

function BedrockCacheLeading(name: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCacheLeading_spec(name = name).call(client = client, on_event = on_event)
}

function BedrockCacheTwice_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCacheTwice",
        target_function: BedrockCacheTwice,
        args: { "name": name },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Stable.
        ${cache(args = { "type": "default" })}
        ${cache(args = { "type": "default", "ttl": "1h" })}
        Greet ${name}.
    `,
    }
}

function BedrockCacheTwice(name: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCacheTwice_spec(name = name).call(client = client, on_event = on_event)
}

test "bedrock_cache_delimiter_dropped" {
    let leading = _cached_body(BedrockCacheLeading_spec("Ada"));
    let system: json = [{ "text": "You greet people." }];
    assert.equal(baml.json.path<json>(leading, ".system"), system);
    let user: json = [{ "text": "Greet Ada." }];
    assert.equal(baml.json.path<json>(leading, ".messages[0].content"), user);

    let twice = _cached_body(BedrockCacheTwice_spec("Ada"));
    let once: json = [{ "text": "Stable." }, { "cachePoint": { "type": "default" } }, { "text": "Greet Ada." }];
    assert.equal(baml.json.path<json>(twice, ".messages[0].content"), once)
}

// `${cache()}` (and null `args`, which is the same thing) takes the client's
// default: `{"type": "default"}` for a Claude or Nova model, whatever region
// prefix or ARN the id is written with. Converse answers 403 to a checkpoint
// on any other family, so those models get no default and the delimiter is
// as if it had not been written: the text around it stays one block.
function BedrockCacheDefault_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCacheDefault",
        target_function: BedrockCacheDefault,
        args: { "name": name },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Stable.
        ${cache()}
        Greet ${name}.
    `,
    }
}

function BedrockCacheDefault(name: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCacheDefault_spec(name = name).call(client = client, on_event = on_event)
}

function _default_cache_content(model: string) -> json {
    let cl = aws.BedrockClient.new(model = model, region = "us-east-1");
    let body = _body(cl, _turn_input(BedrockCacheDefault_spec("Ada"), _empty_journal(), _no_tools()));
    baml.json.path<json>(body, ".messages[0].content")
}

function bedrock_cache_default_by_model() -> json[] {
    let models = [
        "anthropic.claude-3-5-haiku-20241022-v1:0",
        "global.anthropic.claude-haiku-4-5-20251001-v1:0",
        "us.amazon.nova-lite-v1:0",
        "arn:aws:bedrock:us-east-1::foundation-model/anthropic.claude-sonnet-4-5-20250929-v1:0",
        "us.meta.llama3-3-70b-instruct-v1:0",
        "mistral.mistral-large-2402-v1:0",
        "arn:aws:bedrock:us-east-1:123456789012:application-inference-profile/abc123",
    ];
    let out: json[] = [];
    for (let model in models) {
        let cl = aws.BedrockClient.new(model = model, region = "us-east-1");
        out.push(cl.default_cache_args());
    }
    out
}

test "bedrock_cache_default_by_model" {
    let expected: json[] = [
        { "type": "default" },
        { "type": "default" },
        { "type": "default" },
        { "type": "default" },
        null,
        null,
        null,
    ];
    assert.equal(bedrock_cache_default_by_model(), expected)
}

test "bedrock_cache_default_args" {
    let marked: json = [{ "text": "Stable." }, { "cachePoint": { "type": "default" } }, { "text": "Greet Ada." }];
    let unmarked: json = [{ "text": "Stable.\n\nGreet Ada." }];
    assert.equal(_default_cache_content("us.anthropic.claude-haiku-4-5-20251001-v1:0"), marked);
    assert.equal(_default_cache_content("us.amazon.nova-lite-v1:0"), marked);
    assert.equal(_default_cache_content("us.meta.llama3-3-70b-instruct-v1:0"), unmarked);
    // null `args` is the default
    let nulled: json = [{ "text": "Stable." }, { "cachePoint": { "type": "default" } }, { "text": "Variable." }];
    assert.equal(baml.json.path<json>(_cached_body(BedrockCacheArgs_spec(null)), ".messages[0].content"), nulled);
    // explicit args are sent as written to a model the default skips
    let llama = aws.BedrockClient.new(model = "us.meta.llama3-3-70b-instruct-v1:0", region = "us-east-1");
    let explicit = _body(
        llama,
        _turn_input(BedrockCacheArgs_spec({ "type": "default" }), _empty_journal(), _no_tools()),
    );
    let checkpoint: json = { "cachePoint": { "type": "default" } };
    assert.equal(baml.json.path<json>(explicit, ".messages[0].content[1]"), checkpoint)
}

// A system-only prompt folds its system blocks into the leading user message;
// the checkpoint moves with them, value intact.
function BedrockCachedSystemOnly_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockCachedSystemOnly",
        target_function: BedrockCachedSystemOnly,
        args: { "name": name },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("system")}
        Greet ${name}.
        ${cache(args = { "type": "default", "ttl": "1h" })}
    `,
    }
}

function BedrockCachedSystemOnly(name: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockCachedSystemOnly_spec(name = name).call(client = client, on_event = on_event)
}

test "bedrock_cache_delimiter_system_folded" {
    let body = _cached_body(BedrockCachedSystemOnly_spec("Ada"));
    let messages: json = [
        {
            "role": "user",
            "content": [{ "text": "Greet Ada." }, { "cachePoint": { "type": "default", "ttl": "1h" } }],
        },
    ];
    assert.is_true(!_mentions(body, "system"));
    assert.equal(baml.json.path<json>(body, ".messages"), messages)
}

// ─── 8. passthrough: additionalModelRequestFields + request_body ─────────────

function bedrock_additional_model_request_fields() -> string {
    let cl = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        additional_model_request_fields = { "top_k": 50, "nulled": null },
    );
    let body = _body(cl, _turn_input(BedrockUserOnly_spec("hi"), _empty_journal(), _no_tools()));
    [
        baml.json.path<int>(body, ".additionalModelRequestFields.top_k").to_string(),
        // The blob is user-authored JSON, so a null inside it is DATA and must
        // survive the request's null pruning.
        _mentions(body, "nulled").to_string(),
    ].join("|")
}

test "bedrock_additional_model_request_fields" {
    assert.equal(bedrock_additional_model_request_fields(), "50|true")
}

// `request_body` deep-merges over the serialized request as the last step:
// maps merge, `null` deletes, everything else replaces.
function bedrock_request_body_merge() -> string {
    let cl = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        max_tokens = 100,
        temperature = 0.3,
        request_body = {
            "inferenceConfig": { "temperature": null, "topP": 0.9 },
            "guardrailConfig": { "guardrailIdentifier": "g1" },
        },
    );
    let body = _body(cl, _turn_input(BedrockUserOnly_spec("hi"), _empty_journal(), _no_tools()));
    [
        baml.json.path<int>(body, ".inferenceConfig.maxTokens").to_string(),
        // a null override DELETES the key the client injected
        _mentions(body, "temperature").to_string(),
        baml.json.path<float>(body, ".inferenceConfig.topP").to_string(),
        baml.json.path<string>(body, ".guardrailConfig.guardrailIdentifier"),
    ].join("|")
}

test "bedrock_request_body_merge" {
    assert.equal(bedrock_request_body_merge(), "100|false|0.9|g1")
}

// ─── 9. user headers and query params ────────────────────────────────────────
//
// Both are applied BEFORE signing, so the signature covers them
// (`build_request/mod.rs:112-125,145`).

function bedrock_headers_and_query() -> string {
    let extra_headers: map<string, string> = {
        "X-Amzn-Bedrock-Trace": "ENABLED",
        "Content-Type": "application/json; charset=utf-8",
    };
    let query: map<string, string> = { "traceId": "abc/def" };
    let cl = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        headers = extra_headers,
        query_params = query,
    );
    let request = aws.internal.build_request(
        cl,
        _turn_input(BedrockUserOnly_spec("hi"), _empty_journal(), _no_tools()),
    );
    [
        request.headers.get("x-amzn-bedrock-trace") ?? "",
        // A user header replaces the client's own, lowercased — never duplicated.
        request.headers.get("content-type") ?? "",
        request.url,
    ].join("|")
}

test "bedrock_headers_and_query" {
    let got = bedrock_headers_and_query();
    assert.contains(got, "ENABLED|application/json; charset=utf-8|");
    assert.contains(got, "/converse?traceId=abc%2Fdef")
}

// ─── 10. media ───────────────────────────────────────────────────────────────

function bedrock_image_base64() -> string {
    let picture = baml.media.Image.from_base64("SGVsbG8=", "image/png");
    let input = _turn_input(BedrockVision_spec(picture), _empty_journal(), _no_tools());
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".messages[0].content[0].text"),
        baml.json.path<string>(body, ".messages[0].content[1].image.format"),
        baml.json.path<string>(body, ".messages[0].content[1].image.source.bytes"),
        _mentions(body, "s3Location").to_string(),
    ].join("|")
}

test "bedrock_image_base64" {
    assert.equal(bedrock_image_base64(), "Look at|png|SGVsbG8=|false")
}

function bedrock_video_s3() -> string {
    let clip = baml.media.Video.from_url("s3://bucket/clip.mp4", "video/mp4");
    let input = _turn_input(BedrockClip_spec(clip), _empty_journal(), _no_tools());
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".messages[0].content[1].video.format"),
        baml.json.path<string>(body, ".messages[0].content[1].video.source.s3Location.uri"),
        _mentions(body, "bytes").to_string(),
    ].join("|")
}

test "bedrock_video_s3" {
    assert.equal(bedrock_video_s3(), "mp4|s3://bucket/clip.mp4|false")
}

// A video URL that is not `s3://` is rejected with the URL in the message
// (`bedrock_non_s3_url_rejected`, `build_request/bedrock.rs:851-870`). Videos
// are never inlined, so no network call happens here.
function bedrock_non_s3_video_rejected() -> string {
    let clip = baml.media.Video.from_url("https://example.com/clip.mp4", "video/mp4");
    let input = _turn_input(BedrockClip_spec(clip), _empty_journal(), _no_tools());
    let label = aws.internal.build_request(_client(null), input).url catch_all (e) {
        _ => e.to_string(),
    };
    label
}

test "bedrock_non_s3_video_rejected" {
    let got = bedrock_non_s3_video_rejected();
    assert.contains(got, "Bedrock requires s3:// URIs for video URLs");
    assert.contains(got, "https://example.com/clip.mp4")
}

// An unsupported container is named rather than silently sent.
function bedrock_unsupported_image_format_rejected() -> string {
    let picture = baml.media.Image.from_base64("SGVsbG8=", "image/tiff");
    let input = _turn_input(BedrockVision_spec(picture), _empty_journal(), _no_tools());
    let label = aws.internal.build_request(_client(null), input).url catch_all (e) {
        _ => e.to_string(),
    };
    label
}

test "bedrock_unsupported_image_format_rejected" {
    assert.contains(bedrock_unsupported_image_format_rejected(), "unsupported image format for Bedrock")
}

// `AudioSource` is a `bytes | s3Location` union exactly like the other three
// media sources, so `s3://` audio lowers to an `s3Location` instead of being
// hard-rejected. `s3://` is never fetched (it is not an HTTP scheme), so this
// makes no network call.
function bedrock_audio_s3() -> string {
    let clip = baml.media.Audio.from_url("s3://bucket/take.mp3", "audio/mpeg");
    let input = _turn_input(BedrockListen_spec(clip), _empty_journal(), _no_tools());
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".messages[0].content[1].audio.format"),
        baml.json.path<string>(body, ".messages[0].content[1].audio.source.s3Location.uri"),
        _mentions(body, "bytes").to_string(),
    ].join("|")
}

test "bedrock_audio_s3" {
    assert.equal(bedrock_audio_s3(), "mp3|s3://bucket/take.mp3|false")
}

// Inline audio still takes the bytes member, and the format map covers the
// current 15-value `AudioBlock.format` enum rather than sys_llm's five.
function bedrock_audio_base64() -> string {
    let clip = baml.media.Audio.from_base64("SGVsbG8=", "audio/opus");
    let input = _turn_input(BedrockListen_spec(clip), _empty_journal(), _no_tools());
    let body = _body(_client(null), input);
    [
        baml.json.path<string>(body, ".messages[0].content[1].audio.format"),
        baml.json.path<string>(body, ".messages[0].content[1].audio.source.bytes"),
        _mentions(body, "s3Location").to_string(),
    ].join("|")
}

test "bedrock_audio_base64" {
    assert.equal(bedrock_audio_base64(), "opus|SGVsbG8=|false")
}

// Every LOCAL, pre-send rejection carries ONE typed identity —
// `ai.errors.InvalidRequest` with no status code — the same class an
// unresolvable region or a signing failure throws. `baml.errors.InvalidArgument`
// would be flattened into an untyped `UnknownError` by `invoke`'s `normalize`.
function bedrock_local_rejection_identity() -> string {
    let tiff = baml.media.Image.from_base64("SGVsbG8=", "image/tiff");
    let ogg = baml.media.Audio.from_base64("SGVsbG8=", "audio/basic");
    let over = aws.BedrockClient.new(
        model = _model(),
        region = "us-east-1",
        max_tokens = 2147483648,
    );
    let plain = _turn_input(BedrockUserOnly_spec("hi"), _empty_journal(), _no_tools());
    [
        _build_label(_client(null), _turn_input(BedrockVision_spec(tiff), _empty_journal(), _no_tools())),
        _build_label(_client(null), _turn_input(BedrockListen_spec(ogg), _empty_journal(), _no_tools())),
        _build_label(over, plain),
    ].join("|")
}

test "bedrock_local_rejection_identity" {
    assert.equal(
        bedrock_local_rejection_identity(),
        "InvalidRequest/-1|InvalidRequest/-1|InvalidRequest/-1",
    )
}

// ─── 11. response parse ──────────────────────────────────────────────────────
//
// Ported from `parse_response/bedrock.rs:142-322`, minus the two behaviors that
// were bugs: the hardcoded `cached_input_tokens: None` (G3) and the
// "no text blocks" error, which made a tool-only turn unrepresentable.

function _parse(raw: json) -> ai.ModelTurn {
    aws.internal.parse_response(baml.json.to<aws.internal.ConverseResponse>(raw))
}

function _parse_usage(raw: json) -> ai.events.Usage? {
    aws.internal.converse_usage(baml.json.to<aws.internal.ConverseResponse>(raw).usage)
}

/// The usage a turn billed to the mocked Bedrock model.
function _bedrock_usage(turn: ai.ModelTurn) -> ai.events.Usage? {
    ai.events.usage_for(ai.events.call_usage(turn.calls), ai.events.ModelKey { provider: "aws-bedrock", model: _model() })
}

// A one-text-block response with the given `stopReason`.
function _with_stop(stop: string) -> json {
    { "output": { "message": { "content": [{ "text": "x" }] } }, "stopReason": stop }
}

function bedrock_parse_text_and_usage() -> string {
    let raw: json = {
        "output": {
            "message": {
                "role": "assistant",
                "content": [{ "text": "First part. " }, { "text": "Second part." }],
            },
        },
        "stopReason": "end_turn",
        "usage": {
            "inputTokens": 10,
            "outputTokens": 15,
            "totalTokens": 25,
            "cacheReadInputTokens": 7,
            "cacheWriteInputTokens": 3,
        },
        "metrics": { "latencyMs": 42 },
    };
    let turn = _parse(raw);
    let usage = _parse_usage(raw);
    [
        turn.terminal_text() ?? "",
        _stop_label(turn),
        (usage?.input_tokens ?? -1).to_string(),
        (usage?.output_tokens ?? -1).to_string(),
        (usage?.cached_input_tokens ?? -1).to_string(),
        turn.content.length().to_string(),
    ].join("|")
}

test "bedrock_parse_text_and_usage" {
    // input_tokens counts the cache reads and writes: 10 + 7 + 3.
    assert.equal(bedrock_parse_text_and_usage(), "Second part.|Complete|20|15|7|2")
}

// A turn whose stop reason means the generation was cut short or is unusable
// must NEVER read as `Complete`: an agent loop would take the truncated text as
// a clean final answer. Only `end_turn`, `stop_sequence` and genuinely unknown
// future values fall through to `Complete`.
function bedrock_parse_stop_reasons() -> string {
    [
        _stop_label(_parse(_with_stop("end_turn"))),
        _stop_label(_parse(_with_stop("stop_sequence"))),
        _stop_label(_parse(_with_stop("max_tokens"))),
        // prompt + output overflowed the context window: the twin of max_tokens
        _stop_label(_parse(_with_stop("model_context_window_exceeded"))),
        _stop_label(_parse(_with_stop("tool_use"))),
        _stop_label(_parse(_with_stop("content_filtered"))),
        _stop_label(_parse(_with_stop("guardrail_intervened"))),
        _stop_label(_parse(_with_stop("something_new"))),
        // stopReason absent entirely
        _stop_label(_parse({ "output": { "message": { "content": [{ "text": "x" }] } } })),
    ].join("|")
}

test "bedrock_parse_stop_reasons" {
    assert.equal(
        bedrock_parse_stop_reasons(),
        "Complete|Complete|MaxTokens|MaxTokens|ToolUse|Refused|Refused|Complete|Complete",
    )
}

// `malformed_model_output` / `malformed_tool_use` say the service could not
// assemble the generation into a message at all. There is no answer to stop on,
// so `parse_response` throws `ai.errors.ParseFailed` (retry-safe, carries the
// raw response) rather than returning a turn; the pure mapper keeps them
// non-Complete too, for any direct caller.
function _stop_or_failure(raw: string) -> string {
    _stop_label(_parse(_with_stop(raw))) catch_all (e) {
        _ => _failure_label(e),
    }
}

function bedrock_parse_malformed_stop() -> string {
    [
        _stop_or_failure("malformed_model_output"),
        _stop_or_failure("malformed_tool_use"),
        `${aws.internal.stop_reason("malformed_model_output")}`,
        `${aws.internal.stop_reason("malformed_tool_use")}`,
    ].join("|")
}

test "bedrock_parse_malformed_stop" {
    assert.equal(
        bedrock_parse_malformed_stop(),
        "ProviderError/malformed_model_output|ProviderError/malformed_tool_use|Refused|Refused",
    )
}

// A tool-only turn parses cleanly — sys_llm errored on it
// (`parse_response/bedrock.rs:89-104`), which would have made tool calling
// impossible.
test "bedrock_parse_tool_use" {
    let raw: json = {
        "output": {
            "message": {
                "role": "assistant",
                "content": [
                    { "text": "Checking." },
                    {
                        "toolUse": { "toolUseId": "tu_1", "name": "get_weather", "input": { "city": "SF" } },
                    },
                ],
            },
        },
        "stopReason": "tool_use",
    };
    let turn = _parse(raw);
    let uses = turn.tool_uses();
    let args: json = { "city": "SF" };
    assert.equal(_stop_label(turn), "ToolUse");
    assert.equal(uses.length(), 1);
    assert.equal(uses.at(0)?.id ?? "", "tu_1");
    assert.equal(uses.at(0)?.name ?? "", "get_weather");
    assert.equal(baml.json.from(uses.at(0)?.args), args)
}

function bedrock_parse_reasoning() -> string {
    let raw: json = {
        "output": {
            "message": {
                "content": [
                    {
                        "reasoningContent": { "reasoningText": { "text": "thinking…", "signature": "sig" } },
                    },
                    { "text": "answer" },
                ],
            },
        },
        "stopReason": "end_turn",
    };
    let turn = _parse(raw);
    [turn.content.length().to_string(), turn.terminal_text() ?? ""].join("|")
}

test "bedrock_parse_reasoning" {
    assert.equal(bedrock_parse_reasoning(), "2|answer")
}

// Empty content is not an error (an empty turn is a legitimate, if unhelpful,
// answer); a missing `output.message` is, because that response is malformed.
function bedrock_parse_empty_and_malformed() -> string {
    let empty = _parse({ "output": { "message": { "role": "assistant", "content": [] } }, "stopReason": "end_turn" });
    let malformed = _stop_label(_parse({ "output": {}, "stopReason": "end_turn" })) catch_all (e) {
        _ => _failure_label(e),
    };
    [empty.content.length().to_string(), malformed].join("|")
}

test "bedrock_parse_empty_and_malformed" {
    assert.equal(bedrock_parse_empty_and_malformed(), "0|InvalidResponse")
}

// Usage is optional on the wire; its absence is not a parse failure
// (`test_parse_no_usage`, :306-322).
function bedrock_parse_no_usage() -> string {
    match (_parse_usage({ "output": { "message": { "content": [{ "text": "hi" }] } }, "stopReason": "end_turn" })) {
        null => "no-usage",
        _ => "usage",
    }
}

test "bedrock_parse_no_usage" {
    assert.equal(bedrock_parse_no_usage(), "no-usage")
}

// ─── 12. the full path against the mock (sign -> send -> parse) ──────────────

function bedrock_invoke_against_mock() -> string {
    let canned = `{"output":{"message":{"role":"assistant","content":[{"text":"pong"}]}},"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":2,"totalTokens":12,"cacheReadInputTokens":4}}`;
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(canned)],
        (mock: root.llm_mock.MockJsonServer) -> {
            let cl = _client(mock.base_url());
            let turn = cl.invoke(
                _turn_input(BedrockEcho_spec("Say pong."), _empty_journal(), _no_tools()),
            );
            let sent = mock.last_request();
            [
                turn.terminal_text() ?? "",
                (_bedrock_usage(turn)?.cached_input_tokens ?? -1).to_string(),
                sent.method,
                sent.path(),
                baml.json.path<string>(sent.json(), ".messages[0].content[0].text"),
            ].join("|")
        },
    )
}

test "bedrock_invoke_against_mock" {
    assert.equal(
        bedrock_invoke_against_mock(),
        "pong|4|POST|/model/anthropic.claude-3-5-haiku-20241022-v1%3A0/converse|Say pong.",
    )
}

// Signing is the last mutation and it really happens: the request that reaches
// the server carries the SigV4 headers, scoped to `bedrock` in the client's
// region. Asserting the shape rather than the bytes keeps this test about the
// wiring, not about the signer's own contract.
function bedrock_request_is_signed() -> string {
    let canned = `{"output":{"message":{"content":[{"text":"ok"}]}},"stopReason":"end_turn"}`;
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(canned)],
        (mock: root.llm_mock.MockJsonServer) -> {
            let cl = _client(mock.base_url());
            let _ = cl.invoke(
                _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools()),
            );
            let sent = mock.last_request();
            [
                sent.header("authorization") ?? "MISSING",
                if ((sent.header("x-amz-date") ?? "").length() > 0) {
                    "dated"
                } else {
                    "undated"
                },
                // Static credentials carry no session token.
                sent.header("x-amz-security-token") ?? "no-token",
            ].join("|")
        },
    )
}

test "bedrock_request_is_signed" {
    let got = bedrock_request_is_signed();
    assert.contains(got, "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/");
    assert.contains(got, "/us-east-1/bedrock/aws4_request");
    assert.contains(got, "Signature=");
    assert.contains(got, "|dated|no-token")
}

// The static credentials are `ai.Credential`s, read when the request is
// signed: here the key id is `env.PATH`, which any string can stand in for,
// and the signature's credential scope names the value it read.
function bedrock_request_is_signed_with_late_bound_keys() -> string {
    let canned = `{"output":{"message":{"content":[{"text":"ok"}]}},"stopReason":"end_turn"}`;
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(canned)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        let cl = aws.BedrockClient.new(
            model = _model(),
            region = "us-east-1",
            access_key_id = env.PATH,
            secret_access_key = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            endpoint_url = mock.base_url(),
        );
        let _ = cl.invoke(_turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools()));
        mock.last_request().header("authorization") ?? "MISSING"
    })
}

test "bedrock_request_is_signed_with_late_bound_keys" {
    let path = baml.env.get("PATH") ?? baml.sys.panic("PATH is unset");
    assert.contains(bedrock_request_is_signed_with_late_bound_keys(), `AWS4-HMAC-SHA256 Credential=${path}/`)
}

// ─── 13. error taxonomy ──────────────────────────────────────────────────────
//
// The discipline PLAN §7 demands: a 4xx must NOT become a `NetworkFailure`;
// it stays an `InvalidRequest` with its status, so a retry judgment can tell
// a rejection from a transport failure.

function _invoke_error(status: int, body: string) -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.error(status, body)],
        (mock: root.llm_mock.MockJsonServer) -> {
            let cl = _client(mock.base_url());
            let input = _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools());
            let label = _stop_label(cl.invoke(input)) catch_all (e) {
                _ => _failure_label(e),
            };
            label
        },
    )
}

function bedrock_error_taxonomy() -> string {
    [
        _invoke_error(400, `{"message":"ValidationException: bad input"}`),
        _invoke_error(403, `{"message":"AccessDeniedException"}`),
        _invoke_error(429, `{"message":"ThrottlingException"}`),
        _invoke_error(500, `{"message":"InternalServerException"}`),
    ].join("|")
}

test "bedrock_error_taxonomy" {
    assert.equal(
        bedrock_error_taxonomy(),
        "InvalidRequest/400|InvalidRequest/403|RateLimited|NetworkFailure",
    )
}

// A 200 whose body is not a Converse response is a ParseFailed, never a
// silently empty turn.
function bedrock_garbage_body() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok("not json at all")],
        (mock: root.llm_mock.MockJsonServer) -> {
            let cl = _client(mock.base_url());
            let input = _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools());
            let label = _stop_label(cl.invoke(input)) catch_all (e) {
                _ => _failure_label(e),
            };
            label
        },
    )
}

test "bedrock_garbage_body" {
    assert.equal(bedrock_garbage_body(), "InvalidResponse")
}

// ─── 13. streaming (ConverseStream) ──────────────────────────────────────────

function _stream_frames(stop: string, with_metadata: bool) -> uint8array[] {
    let frames = [
        root.llm_mock.eventstream_event("messageStart", `{"role":"assistant"}`),
        root.llm_mock.eventstream_event(
            "contentBlockDelta",
            `{"contentBlockIndex":0,"delta":{"text":"po"}}`,
        ),
        // Reasoning deltas are not answer text, exactly as `invoke` keeps
        // reasoning out of the Text blocks.
        root.llm_mock.eventstream_event(
            "contentBlockDelta",
            `{"contentBlockIndex":0,"delta":{"reasoningContent":{"text":"SECRET"}}}`,
        ),
        root.llm_mock.eventstream_event(
            "contentBlockDelta",
            `{"contentBlockIndex":0,"delta":{"text":"ng"}}`,
        ),
        root.llm_mock.eventstream_event("contentBlockStop", `{"contentBlockIndex":0}`),
        root.llm_mock.eventstream_event("messageStop", `{"stopReason":"${stop}"}`),
    ];
    if (with_metadata) {
        frames.push(
            root.llm_mock.eventstream_event(
                "metadata",
                `{"usage":{"inputTokens":10,"outputTokens":2,"totalTokens":12},"metrics":{"latencyMs":100}}`,
            ),
        );
    }
    frames
}

// The ConverseStream event model decodes every event type, including the
// members the TurnStream does not use (tool-use start and input deltas,
// reasoning and citation deltas, metrics, trace, performance config), and an
// event type it does not know is null rather than an error.
function bedrock_stream_event_model() -> string {
    let out: string[] = [];
    let events = [
        ["messageStart", `{"role":"assistant","p":"padding"}`],
        ["contentBlockStart", `{"contentBlockIndex":1,"start":{"toolUse":{"toolUseId":"tu_1","name":"weather"}}}`],
        ["contentBlockDelta", `{"contentBlockIndex":1,"delta":{"toolUse":{"input":"{\\"city\\":"}}}`],
        ["contentBlockDelta", `{"contentBlockIndex":0,"delta":{"reasoningContent":{"signature":"sig"}}}`],
        ["contentBlockDelta", `{"contentBlockIndex":0,"delta":{"citation":{"title":"doc","sourceContent":[{"text":"quote"}],"location":{"documentPage":{"documentIndex":0,"start":2,"end":3}}}}}`],
        ["contentBlockStop", `{"contentBlockIndex":1}`],
        ["messageStop", `{"stopReason":"tool_use","additionalModelResponseFields":{"k":1}}`],
        ["metadata", `{"usage":{"inputTokens":10,"outputTokens":2,"totalTokens":12},"metrics":{"latencyMs":321},"trace":{"guardrail":{}},"performanceConfig":{"latency":"optimized"}}`],
        ["somethingNew", `{}`],
    ];
    for (let pair in events) {
        let decoded = aws.internal.decode_stream_event(pair.at(0) ?? "", pair.at(1) ?? "");
        let label = match (decoded) {
            let e: aws.internal.MessageStartEvent => `start:${e.role ?? "-"}`,
            let e: aws.internal.ContentBlockStartEvent => {
                `block_start:${e.contentBlockIndex ?? -1}:${e.start?.toolUse?.name ?? "-"}:${e.start?.toolUse?.toolUseId ?? "-"}`
            },
            let e: aws.internal.ContentBlockDeltaEvent => {
                if let tool: aws.internal.ToolUseBlockDelta = e.delta?.toolUse {
                    `tool_input:${tool.input ?? "-"}`
                } else if let reasoning: aws.internal.ReasoningContentBlockDelta = e.delta?.reasoningContent {
                    `reasoning_signature:${reasoning.signature ?? "-"}`
                } else if let citation: aws.internal.CitationsDelta = e.delta?.citation {
                    `citation:${citation.title ?? "-"}:${citation.sourceContent?.at(0)?.text ?? "-"}:${citation.location?.documentPage?.start ?? -1}`
                } else {
                    "delta:?"
                }
            },
            let e: aws.internal.ContentBlockStopEvent => `block_stop:${e.contentBlockIndex ?? -1}`,
            let e: aws.internal.MessageStopEvent => {
                `stop:${e.stopReason ?? "-"}:${baml.json.path_or<int>(e.additionalModelResponseFields ?? {}, ".k", -1)}`
            },
            let e: aws.internal.ConverseStreamMetadataEvent => {
                `metadata:${e.usage?.totalTokens ?? -1}:${e.metrics?.latencyMs ?? -1}:${e.performanceConfig?.latency ?? "-"}:${e.trace != null}`
            },
            null => "unknown",
        };
        out.push(label);
    }
    let failure = baml.json.to<aws.internal.ModelStreamErrorException>(
        { "message": "boom", "originalStatusCode": 424, "originalMessage": "upstream" },
    );
    out.push(`exception:${failure.message ?? "-"}:${failure.originalStatusCode ?? -1}:${failure.originalMessage ?? "-"}`);
    out.join("|")
}

test "bedrock_stream_event_model" {
    assert.equal(
        bedrock_stream_event_model(),
        [
            "start:assistant",
            "block_start:1:weather:tu_1",
            "tool_input:{\"city\":",
            "reasoning_signature:sig",
            "citation:doc:quote:2",
            "block_stop:1",
            "stop:tool_use:1",
            "metadata:12:321:optimized:true",
            "unknown",
            "exception:boom:424:upstream",
        ].join("|"),
    )
}

// The streamed turn's answer text.
function _stream_text(cl: aws.BedrockClient, input: ai.ModelTurnInput) -> string {
    let text = cl.invoke_stream(input).final_turn().terminal_text() ?? "";
    text
}

// Text deltas accumulate into the answer, stopReason and usage fold into the
// final turn, and the request is the signed ConverseStream call.
function bedrock_stream_text() -> string {
    root.llm_mock.mock_eventstream_serve(
        _stream_frames("end_turn", true),
        (mock: root.llm_mock.MockSseServer) -> {
            let cl = _client(mock.base_url());
            let stream = cl.invoke_stream(
                _turn_input(BedrockEcho_spec("Say pong."), _empty_journal(), _no_tools()),
            );
            let deltas: string[] = [];
            while (true) {
                match (stream.next()) {
                    let d: ai.stream.Done => break,
                    let chunk: string[] => {
                        deltas = deltas.concat(chunk);
                        null
                    },
                };
            }
            let turn = stream.final_turn();
            let sent = mock.last_request();
            [
                deltas.join("+"),
                turn.terminal_text() ?? "",
                _stop_label(turn),
                `${_bedrock_usage(turn)?.input_tokens ?? -1}/${_bedrock_usage(turn)?.output_tokens ?? -1}`,
                sent.path(),
                sent.header("accept") ?? "",
                `${(sent.header("authorization") ?? "").starts_with("AWS4-HMAC-SHA256")}`,
            ].join("|")
        },
    )
}

test "bedrock_stream_text" {
    assert.equal(
        bedrock_stream_text(),
        "po+ng|pong|Complete|10/2|/model/anthropic.claude-3-5-haiku-20241022-v1%3A0/converse-stream|application/vnd.amazon.eventstream|true",
    )
}

// The typed path a streaming call takes.
function bedrock_stream_from_spec() -> string {
    root.llm_mock.mock_eventstream_serve(
        _stream_frames("end_turn", true),
        (mock: root.llm_mock.MockSseServer) -> {
            let cl = _client(mock.base_url());
            ai.stream.from_spec<string>(BedrockEcho_spec("Say pong."), client = cl).final()
        },
    )
}

test "bedrock_stream_from_spec" {
    assert.equal(bedrock_stream_from_spec(), "pong")
}

function bedrock_stream_max_tokens() -> string {
    root.llm_mock.mock_eventstream_serve(
        _stream_frames("max_tokens", true),
        (mock: root.llm_mock.MockSseServer) -> {
            let cl = _client(mock.base_url());
            let input = _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools());
            _stop_label(cl.invoke_stream(input).final_turn())
        },
    )
}

test "bedrock_stream_max_tokens" {
    assert.equal(bedrock_stream_max_tokens(), "MaxTokens")
}

// `metadata` is ConverseStream's last event. A connection that closes after
// messageStop but before it is a truncated turn: a retry-safe NetworkFailure,
// never `pong` reported as a complete answer.
function bedrock_stream_truncated() -> string {
    root.llm_mock.mock_eventstream_serve(
        _stream_frames("end_turn", false),
        (mock: root.llm_mock.MockSseServer) -> {
            let cl = _client(mock.base_url());
            let input = _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools());
            _stream_text(cl, input) catch_all (e) {
                _ => _failure_label(e),
            }
        },
    )
}

test "bedrock_stream_truncated" {
    assert.equal(bedrock_stream_truncated(), "NetworkFailure")
}

// A modeled exception frame mid-stream retains its native provider identity.
function bedrock_stream_exception(exception_type: string) -> string {
    let frames = [
        root.llm_mock.eventstream_event("messageStart", `{"role":"assistant"}`),
        root.llm_mock.eventstream_event(
            "contentBlockDelta",
            `{"contentBlockIndex":0,"delta":{"text":"par"}}`,
        ),
        root.llm_mock.eventstream_exception(exception_type, "stream failed"),
    ];
    root.llm_mock.mock_eventstream_serve(
        frames,
        (mock: root.llm_mock.MockSseServer) -> {
            let cl = _client(mock.base_url());
            let input = _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools());
            _stream_text(cl, input) catch_all (e) {
                _ => _failure_label(e),
            }
        },
    )
}

test "bedrock_stream_exceptions" {
    assert.equal(
        [
            bedrock_stream_exception("throttlingException"),
            bedrock_stream_exception("validationException"),
            bedrock_stream_exception("modelStreamErrorException"),
            bedrock_stream_exception("serviceUnavailableException"),
        ].join("|"),
        "ProviderError/throttlingException|ProviderError/validationException|ProviderError/modelStreamErrorException|ProviderError/serviceUnavailableException",
    )
}

// A non-2xx before the stream opens classifies like `invoke`'s errors, so a
// 403 is never a retry-safe NetworkFailure.
function bedrock_stream_http_error(status: int) -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.error(status, `{"message":"nope"}`)],
        (mock: root.llm_mock.MockJsonServer) -> {
            let cl = _client(mock.base_url());
            let input = _turn_input(BedrockEcho_spec("hi"), _empty_journal(), _no_tools());
            _stream_text(cl, input) catch_all (e) {
                _ => _failure_label(e),
            }
        },
    )
}

test "bedrock_stream_http_errors" {
    assert.equal(
        [bedrock_stream_http_error(403), bedrock_stream_http_error(429), bedrock_stream_http_error(500)].join("|"),
        "InvalidRequest/403|RateLimited|NetworkFailure",
    )
}

// ─── 14. live ────────────────────────────────────────────────────────────────
//
// Real Bedrock. Gated twice: the `live` test profile selects the testset, and
// the leaf is registered only when `AWS_PROFILE` is set — Infisical carries no
// AWS keys for this account, so the only verification path is a local SSO
// session (`aws sso login --profile boundaryml-dev`). Without one the testset
// registers nothing and the run stays green; `llm_live_smoke` keeps the
// overall `--profile live` selection non-empty.
//
// `amazon.nova-micro-v1:0` is the cheapest on-demand Bedrock model and is
// known-enabled on this account. There is no `bedrock/` client shorthand yet,
// so the client is constructed and handed to the agent explicitly.

function LiveBedrockEcho_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "LiveBedrockEcho",
        target_function: LiveBedrockEcho,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}Reply with exactly one word. ${question}
    `,
    }
}

function LiveBedrockEcho(question: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    LiveBedrockEcho_spec(question = question).call(client = client, on_event = on_event)
}

function live_bedrock_answers() -> bool {
    let cl = aws.BedrockClient.new(
        model = "amazon.nova-micro-v1:0",
        region = baml.env.get("AWS_REGION") ?? "us-east-1",
        profile = baml.env.get("AWS_PROFILE"),
        max_tokens = 64,
    );
    let result = ai.Agent.new(client = cl).run(LiveBedrockEcho_spec("Say pong."));
    result.value.trim().length() > 0
}

function live_bedrock_streams() -> bool {
    let cl = aws.BedrockClient.new(
        model = "amazon.nova-micro-v1:0",
        region = baml.env.get("AWS_REGION") ?? "us-east-1",
        profile = baml.env.get("AWS_PROFILE"),
        max_tokens = 64,
    );
    let stream = ai.stream.from_spec<string>(LiveBedrockEcho_spec("Say pong."), client = cl);
    stream.final().trim().length() > 0
}

testset "live" with testing.Sequential() {
    if (baml.env.get("AWS_PROFILE") != null) {
        test "bedrock" {
            assert.is_true(live_bedrock_answers())
        }
        test "bedrock_stream" {
            assert.is_true(live_bedrock_streams())
        }
    } else {
        log.warn("live::bedrock not registered: AWS_PROFILE is unset (local SSO session required)")
    }
}

// ─── journal content blocks: media in tool results and user turns ─────────────
//
// Bedrock column of the lowering table (`_lower_block` in bedrock.baml):
// image, pdf and video are Accepted inside `toolResult.content`; audio has
// no toolResult member and Degrades into a trailing user turn.

function _bedrock_media_body(media: image | audio | video | pdf) -> json {
    _body(
        _client(null),
        _turn_input(
            BedrockUserOnly_spec("go"),
            root.llm_mock.media_journal(`bedrock/${_model()}`, media),
            _weather_tools(),
        ),
    )
}

// One merged user message: [toolResult(text), toolResult(text, image), text,
// image]. The text-only result is a single text block.
function bedrock_journal_image_accepted() -> string {
    let body = _bedrock_media_body(root.llm_mock.media_png());
    let m = ".messages[2].content";
    [
        baml.json.path<string>(body, `${m}[0].toolResult.content[0].text`),
        _array_len(body, `${m}[0].toolResult.content`).to_string(),
        baml.json.path<string>(body, `${m}[1].toolResult.content[0].text`),
        baml.json.path<string>(body, `${m}[1].toolResult.content[1].image.format`),
        baml.json.path<string>(body, `${m}[1].toolResult.content[1].image.source.bytes`),
        baml.json.path<string>(body, `${m}[2].text`),
        baml.json.path<string>(body, `${m}[3].image.format`),
        _array_len(body, ".messages").to_string(),
    ].join("|")
}

test "bedrock_journal_image_accepted" {
    assert.equal(
        bedrock_journal_image_accepted(),
        "sunny in SF|1|captured:|png|SGVsbG8=|Screenshot after the tool ran:|png|3",
    )
}

// Degrade: the result keeps its text; the audio follows the toolResult
// blocks behind a note naming the tool, then the user turn carries its own.
function bedrock_journal_audio_degrades() -> string {
    let body = _bedrock_media_body(root.llm_mock.media_mp3());
    let m = ".messages[2].content";
    [
        baml.json.path<string>(body, `${m}[1].toolResult.content[0].text`),
        _array_len(body, `${m}[1].toolResult.content`).to_string(),
        baml.json.path<string>(body, `${m}[2].text`),
        baml.json.path<string>(body, `${m}[3].audio.format`),
        baml.json.path<string>(body, `${m}[4].text`),
        baml.json.path<string>(body, `${m}[5].audio.source.bytes`),
    ].join("|")
}

test "bedrock_journal_audio_degrades" {
    assert.equal(
        bedrock_journal_audio_degrades(),
        `captured:|1|${root.llm_mock.degrade_note("capture")}|mp3|Screenshot after the tool ran:|QUJD`,
    )
}

function BedrockLookAtVideo_spec(v: video) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "BedrockLookAtVideo",
        target_function: BedrockLookAtVideo,
        args: { "v": v },
        default_client: anthropic.Client.new(model = "claude-haiku-4-5"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Look ${v}
    `,
    }
}

function BedrockLookAtVideo(v: video, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    BedrockLookAtVideo_spec(v = v).call(client = client, on_event = on_event)
}

test "bedrock_rejects_media_of_no_kind_without_fetching_it" {
    // Nothing listens on this port: a fetch would fail with an I/O error,
    // not the rejection.
    let video = baml.media.Video.from_url("http://127.0.0.1:1/video", "application/octet-stream");
    let spec = BedrockLookAtVideo_spec(video);
    let cl = aws.BedrockClient.new(
        model = "m",
        region = "us-east-1",
        access_key_id = "AKIAIOSFODNN7EXAMPLE",
        secret_access_key = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
    );
    let input = ai.ModelTurnInput {
        prompt: spec.prompt_template,
        journal: ai.Journal { log: [] },
        toolbox: spec.tools(),
        output_type: spec.output_type(),
    };
    let label = aws.internal.build_request(cl, input, preview = false).url catch_all (e) {
        _ => e.to_string(),
    };
    assert.contains(label, "Bedrock does not support media with MIME type application/octet-stream");
}
