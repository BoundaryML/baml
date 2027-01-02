// The chat-completions family (`openai.{ChatClient,GenericClient,AzureClient,
// OllamaClient,OpenRouterClient}`) driven against the shared mock provider in
// ../llm_mock.
//
// What is asserted here is the WIRE: the exact JSON body, URL, query string and
// headers each client puts on the socket, and the exact `ai.ModelTurn` it
// builds back out of a canned response. The request-shape cases port the
// assertions from `crates/sys_llm/src/build_request/openai/chat_completions.rs`
// (`chat_single_message`, `chat_multiple_messages`, `chat_image_url`,
// `chat_image_base64`, `azure_defaults_max_tokens_4096`,
// `azure_max_completion_tokens_forwarded`, `openai_no_default_max_tokens`),
// which are the ground truth for the family.
//
// Corpus rules (see ../llm_mock/README.md): every case body is a top-level
// `function` — test-block locals are boxed by the VM — and the `test` block only
// asserts. Cross-namespace references are `root.`-absolute.

// ─── fixtures ────────────────────────────────────────────────────────────────

function ChatEcho_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatEcho",
        target_function: ChatEcho,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("system")}
        You are terse.
        ${role("user")}
        ${question}
    `,
    }
}

function ChatEcho(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatEcho_spec(question = question).call(client = own client, on_event = own on_event)
}

// No `${role(...)}` marker anywhere: the whole prompt is role-less content.
function ChatBare_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatBare",
        target_function: ChatBare,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Answer briefly: ${question}`,
    }
}

function ChatBare(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatBare_spec(question = question).call(client = own client, on_event = own on_event)
}

function ChatVision_spec(photo: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatVision",
        target_function: ChatVision,
        args: { "photo": photo.clone() },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Describe ${photo}
    `,
    }
}

function ChatVision(photo: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatVision_spec(photo = photo).call(client = own client, on_event = own on_event)
}

/// Report the weather in a city.
function chat_get_weather(city: string) -> string {
    own answer = `sunny in ${city}`;
    answer
}

/// The usage a chat turn billed under the chat client's provider id and the
/// model it reports.
function _chat_usage(turn: ai.ModelTurn) -> ai.events.Usage? {
    ai.events.usage_for(ai.events.call_usage(turn.calls), ai.events.ModelKey { provider: "openai-chat", model: turn.resolved_model?.model })
}

// A turn input below the runner: no SAP, no journal, no toolbox.
function _chat_input(question: string) -> ai.ModelTurnInput {
    own spec = ChatEcho_spec(question);
    own toolbox = spec.tools();
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: ai.Journal { log: [] },
        toolbox: own toolbox,
        output_type: own output_type,
    }
}

// The same, with a prior tool round already on the record and a live toolbox.
function _chat_input_with_history() -> ai.ModelTurnInput {
    own spec = ChatEcho_spec("and tomorrow?");
    own args: map<string, unknown> = { "city": "SF" };
    own journal = ai.Journal {
        log: [
            ai.events.UserMessage.new("weather in SF?"),
            ai.events.AssistantMessage {
                content: [
                    ai.content.Text { text: "checking" },
                    ai.content.ToolUse { id: "call_1", name: "chat_get_weather", args: args },
                ],
                resolved_model: ai.events.ModelKey { provider: "openai-chat", model: "gpt-4o-mini" },
                requested_model: "gpt-4o-mini",
            },
            ai.events.ToolCompleted.new("call_1", "sunny in SF"),
        ],
    };
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: journal,
        toolbox: ai.tools.Toolbox.new([ai.tools.tool(chat_get_weather)]),
        output_type: own output_type,
    }
}

function _chat_vision_input(photo: image) -> ai.ModelTurnInput {
    own spec = ChatVision_spec(photo);
    own toolbox = spec.tools();
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: ai.Journal { log: [] },
        toolbox: own toolbox,
        output_type: own output_type,
    }
}

// A complete, ordinary chat-completions success body.
function _chat_ok_body() -> string {
    own body = `{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"gpt-4o-mini","choices":[{"index":0,"message":{"role":"assistant","content":"pong","refusal":null},"logprobs":null,"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":2,"total_tokens":11,"prompt_tokens_details":{"cached_tokens":4},"completion_tokens_details":{"reasoning_tokens":1}}}`;
    body
}

// The body's top-level keys, in wire order — the assertion that an unset option
// is ABSENT rather than sent as null.
function _chat_top_keys(body: json) -> string {
    match (body) {
        borrow object: map<string, json> => object.keys().collect().join(","),
        _ => "-",
    }
}

// The failure taxonomy of one thrown error, as a comparable label.
function _chat_failure_label(own error: ai.errors.RaisedInClient) -> string {
    match (ai.errors.normalize(own error)) {
        borrow f: ai.errors.RateLimited => `RateLimited/${f.retry_safety()}`,
        borrow f: ai.errors.InvalidRequest => `InvalidRequest/${f.status_code ?? -1}/${f.retry_safety()}`,
        borrow f: ai.errors.NetworkFailure => `NetworkFailure/${f.retry_safety()}`,
        borrow f: ai.errors.ParseFailed => "ParseFailed",
        borrow f: ai.errors.InvalidResponse => "InvalidResponse",
        borrow f: ai.errors.ProviderError => "ProviderError",
        _ => "other",
    }
}

// ─── request shape: openai.ChatClient ────────────────────────────────────────

// The plain OpenAI request: POST /chat/completions, bearer auth, one message
// per prompt role, content as an array of typed `text` parts, and nothing else
// on the body — no `max_tokens` default, no nulls for unset options
// (sys_llm `openai_no_default_max_tokens`, `chat_multiple_messages`).
function chat_openai_request_shape() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(
                model = "gpt-4o-mini",
                api_key = "test-key",
                base_url = mock.base_url(),
            );
            own turn = cl.invoke(_chat_input("Say pong."));
            own sent = mock.last_request();
            own body = sent.json();
            [
                sent.method,
                sent.path(),
                sent.header("authorization") ?? "-",
                sent.header("content-type") ?? "-",
                baml.json.path<string>(body, ".model"),
                baml.json.path<string>(body, ".messages[0].role"),
                baml.json.path<string>(body, ".messages[0].content[0].type"),
                baml.json.path<string>(body, ".messages[1].role"),
                _chat_top_keys(body),
                turn.terminal_text() ?? "-",
                `${turn.stop_reason}`,
                `${_chat_usage(turn)?.input_tokens ?? -1}/${_chat_usage(turn)?.output_tokens ?? -1}/${_chat_usage(turn)?.cached_input_tokens ?? -1}/${_chat_usage(turn)?.reasoning_tokens ?? -1}`,
            ].join("|")
        },
    )
}

test "chat_openai_request_shape" {
    assert.equal(
        chat_openai_request_shape(),
        "POST|/chat/completions|Bearer test-key|application/json|gpt-4o-mini|system|text|user|model,messages|pong|Complete|9/2/4/1",
    )
}

function chat_request_timeout() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(
                api_key = "k",
                base_url = mock.base_url(),
                timeout = baml.time.Duration.from_milliseconds(20),
            );
            own outcome = `turn:${cl.invoke(_chat_input("hi")).terminal_text() ?? ""}` catch_all (e) {
                own timeout: baml.errors.Timeout => `Timeout:${timeout.timeout_type}`,
                _ => `other:${e.to_string()}`,
            };
            `${outcome}`
        },
        response_delay_ms = 200,
    )
}

test "chat_request_timeout" {
    assert.equal(chat_request_timeout(), "Timeout:timeout")
}

// The prompt text itself survives role splitting.
function chat_openai_message_text() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = cl.invoke(_chat_input("Say pong."));
            own body = mock.last_request().json();
            baml.json.path<string>(body, ".messages[0].content[0].text").trim()
                + "//"
                + baml.json.path<string>(body, ".messages[1].content[0].text").trim()
        },
    )
}

test "chat_openai_message_text" {
    assert.equal(chat_openai_message_text(), "You are terse.//Say pong.")
}

// A prompt with no `${role(...)}` marker is legacy system content.
// `ai.internal.assemble_llm_prompt` applies this compatibility default while the
// standalone `prompt` tag remains role-less unless explicitly marked.
function chat_roleless_defaults_to_system() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own spec = ChatBare_spec("Say pong.");
            own toolbox = spec.tools();
            own output_type = spec.output_type();
            own ai.FunctionSpec<string> { prompt_template } = spec;
            own input = ai.ModelTurnInput {
                prompt: own prompt_template,
                journal: ai.Journal { log: [] },
                toolbox: own toolbox,
                output_type: own output_type,
            };
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = cl.invoke(input);
            own body = mock.last_request().json();
            baml.json.path<string>(body, ".messages[0].role")
                + "|"
                + `${baml.json.path<json[]>(body, ".messages").length()}`
        },
    )
}

test "chat_roleless_defaults_to_system" {
    assert.equal(chat_roleless_defaults_to_system(), "system|1")
}

// First-class typed parameters lower into their wire keys; the `request_body`
// passthrough merges LAST and a null value deletes a key the client set.
function chat_openai_passthrough() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own overrides: baml.json.json = {
                "temperature": 0.9,
                "frequency_penalty": 0.5,
                "seed": null,
            };
            own cl = openai.ChatClient.new(
                model = "gpt-4o-mini",
                api_key = "test-key",
                base_url = mock.base_url(),
                temperature = 0.1,
                max_tokens = 256,
                top_p = 0.8,
                stop = ["END"],
                seed = 7,
                headers = { "x-trace": "abc" },
                query_params = { "beta": "a b" },
                request_body = own overrides,
            );
            own _ = cl.invoke(_chat_input("hi"));
            own sent = mock.last_request();
            own body = sent.json();
            [
                sent.query() ?? "-",
                sent.header("x-trace") ?? "-",
                `${baml.json.path<float>(body, ".temperature")}`,
                `${baml.json.path<int>(body, ".max_tokens")}`,
                `${baml.json.path<float>(body, ".top_p")}`,
                baml.json.path<string>(body, ".stop[0]"),
                `${baml.json.path<float>(body, ".frequency_penalty")}`,
                `${baml.json.path_or<int>(body, ".seed", -1)}`,
            ].join("|")
        },
    )
}

test "chat_openai_passthrough" {
    assert.equal(
        chat_openai_passthrough(),
        "beta=a%20b|abc|0.9|256|0.8|END|0.5|-1",
    )
}

// A user-supplied `authorization` header cannot shadow the endpoint's own
// credential: user headers are applied first, auth last.
function chat_auth_beats_user_headers() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(
                api_key = "real-key",
                base_url = mock.base_url(),
                headers = { "authorization": "Bearer spoofed" },
            );
            own _ = cl.invoke(_chat_input("hi"));
            mock.last_request().header("authorization") ?? "-"
        },
    )
}

test "chat_auth_beats_user_headers" {
    assert.equal(chat_auth_beats_user_headers(), "Bearer real-key")
}

// ─── tools, journal replay, tool_calls parse ─────────────────────────────────

// A toolbox becomes `tools: [{"type":"function","function":{…}}]` +
// `tool_choice: "auto"`; a prior turn replays as an assistant message carrying
// `tool_calls`, followed by a `role: "tool"` message keyed by tool_call_id.
function chat_tools_and_journal_replay() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = cl.invoke(_chat_input_with_history());
            own body = mock.last_request().json();
            [
                baml.json.path<string>(body, ".tools[0].type"),
                baml.json.path<string>(body, ".tools[0].function.name"),
                baml.json.path<string>(body, ".tools[0].function.parameters.type"),
                baml.json.path<string>(body, ".tool_choice"),
                baml.json.path<string>(body, ".messages[2].role"),
                baml.json.path<string>(body, ".messages[2].content"),
                baml.json.path<string>(body, ".messages[3].role"),
                baml.json.path<string>(body, ".messages[3].content"),
                baml.json.path<string>(body, ".messages[3].tool_calls[0].id"),
                baml.json.path<string>(body, ".messages[3].tool_calls[0].type"),
                baml.json.path<string>(body, ".messages[3].tool_calls[0].function.name"),
                baml.json.path<string>(body, ".messages[3].tool_calls[0].function.arguments"),
                baml.json.path<string>(body, ".messages[4].role"),
                baml.json.path<string>(body, ".messages[4].tool_call_id"),
                baml.json.path<string>(body, ".messages[4].content"),
            ].join("|")
        },
    )
}

test "chat_tools_and_journal_replay" {
    assert.equal(
        chat_tools_and_journal_replay(),
        "function|chat_get_weather|object|auto|user|weather in SF?|assistant|checking|call_1|function|chat_get_weather|{\"city\":\"SF\"}|tool|call_1|sunny in SF",
    )
}

// `tool_calls` on the response become `ai.content.ToolUse` blocks with parsed
// arguments — net-new behaviour, neither Rust implementation parsed them.
function chat_parses_tool_calls() -> json {
    own canned = "{\"id\":\"chatcmpl-2\",\"model\":\"gpt-4o-mini\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":null,\"tool_calls\":[{\"id\":\"call_9\",\"type\":\"function\",\"function\":{\"name\":\"chat_get_weather\",\"arguments\":\"{\\\"city\\\":\\\"Paris\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}";
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(canned)],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own turn = cl.invoke(_chat_input("weather?"));
            own uses = turn.tool_uses();
            borrow use = uses.at(0);
            {
                "count": uses.length(),
                "id": use?.id,
                "name": use?.name,
                "args": baml.json.from(use?.args),
                "stop_reason": `${turn.stop_reason}`,
                "text": turn.terminal_text(),
            }
        },
    )
}

test "chat_parses_tool_calls" {
    assert.equal(
        chat_parses_tool_calls(),
        {
            "count": 1,
            "id": "call_9",
            "name": "chat_get_weather",
            "args": { "city": "Paris" },
            "stop_reason": "ToolUse",
            "text": null,
        },
    )
}

// ─── media input ─────────────────────────────────────────────────────────────

// An image URL passes through untouched; base64 becomes a data URL. Both land
// as an `image_url` content part alongside the message's text
// (sys_llm `chat_image_url` / `chat_image_base64`).
function chat_media_parts() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = cl.invoke(
                _chat_vision_input(baml.media.Image.from_url("https://example.com/cat.png", null)),
            );
            own first = mock.last_request().json();
            own _ = cl.invoke(
                _chat_vision_input(baml.media.Image.from_base64("YWJj", "image/jpeg")),
            );
            own second = mock.last_request().json();
            [
                baml.json.path<string>(first, ".messages[0].content[0].type"),
                baml.json.path<string>(first, ".messages[0].content[1].type"),
                baml.json.path<string>(first, ".messages[0].content[1].image_url.url"),
                baml.json.path<string>(second, ".messages[0].content[1].image_url.url"),
            ].join("|")
        },
    )
}

test "chat_media_parts" {
    assert.equal(
        chat_media_parts(),
        "text|image_url|https://example.com/cat.png|data:image/jpeg;base64,YWJj",
    )
}

// ─── openai.GenericClient ────────────────────────────────────────────────────

// All-text messages collapse to a plain string (many OpenAI-compatible servers
// reject `content: [...]`), and no credential is attached when none is set.
function chat_generic_collapses_text() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.GenericClient.new(model = "qwen3", base_url = mock.base_url());
            own _ = cl.invoke(_chat_input("hi"));
            own sent = mock.last_request();
            own body = sent.json();
            [
                sent.header("authorization") ?? "absent",
                baml.json.path<string>(body, ".model"),
                baml.json.path<string>(body, ".messages[0].content").trim(),
                cl.requested_model(),
            ].join("|")
        },
    )
}

test "chat_generic_collapses_text" {
    assert.equal(
        chat_generic_collapses_text(),
        "absent|qwen3|You are terse.|qwen3",
    )
}

// Regression for #4589. Both provider paths receive the exact same answer;
// each result retains the reported omitted/present/explicit-null comparison.
class Issue4589Bbox {
    x: float
    y: float
    w: float
    h: float
}

class Issue4589Source {
    doc_id: string
    page: int
    bbox: Issue4589Bbox?
}

class Issue4589Envelope {
    value: string?
    source: Issue4589Source?
    abstained: bool
    note: string?
}

class Issue4589FourCases {
    optional_omitted: Issue4589Envelope?
    required_omitted: Issue4589Envelope
    optional_present: Issue4589Envelope?
    optional_explicit_null: Issue4589Envelope?
}

function Issue4589Probe_spec(t: string) -> ai.FunctionSpec<Issue4589FourCases> {
    ai.FunctionSpec<Issue4589FourCases> {
        spec_name: "Issue4589Probe",
        target_function: Issue4589Probe,
        args: { "t": t },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${t}\n${ctx.output_format()}`,
    }
}

function Issue4589Probe(t: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Issue4589FourCases {
    Issue4589Probe_spec(t = t).call(client = own client, on_event = own on_event)
}

function _issue_4589_answer() -> string {
    `{"optional_omitted":{"value":"optional-omitted","source":{"doc_id":"d","page":0},"abstained":false},"required_omitted":{"value":"required-omitted","source":{"doc_id":"d","page":0},"abstained":false},"optional_present":{"value":"optional-present","source":{"doc_id":"d","page":0,"bbox":{"x":0.1,"y":0.1,"w":0.1,"h":0.1}},"abstained":false},"optional_explicit_null":{"value":"optional-explicit-null","source":{"doc_id":"d","page":0,"bbox":null},"abstained":false}}`
}

function _issue_4589_chat_response() -> string {
    own answer = baml.json.stringify(_issue_4589_answer());
    `{"id":"chatcmpl-4589","model":"m","choices":[{"index":0,"message":{"role":"assistant","content":${answer}},"finish_reason":"stop"}]}`
}

function _issue_4589_responses_response() -> string {
    own answer = baml.json.stringify(_issue_4589_answer());
    `{"id":"resp-4589","model":"m","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":${answer}}]}]}`
}

function _issue_4589_result_label(path: string, value: Issue4589FourCases) -> string {
    [
        path,
        value.optional_omitted?.value ?? "NULLED",
        value.required_omitted.value ?? "NULLED",
        value.optional_present?.value ?? "NULLED",
        value.optional_explicit_null?.value ?? "NULLED",
    ].join("|")
}

function issue_4589_chat_preserves_omitted_nested_optional_class() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_issue_4589_chat_response())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.GenericClient.new(
                model = "m",
                base_url = mock.base_url() + "/v1",
            );
            own result = ai.Agent.new(client = own cl).run(Issue4589Probe_spec("probe")).value;
            _issue_4589_result_label(mock.last_request().path(), result)
        },
    )
}

test "issue_4589_chat_preserves_omitted_nested_optional_class" {
    assert.equal(
        issue_4589_chat_preserves_omitted_nested_optional_class(),
        "/v1/chat/completions|optional-omitted|required-omitted|optional-present|optional-explicit-null",
    )
}

function issue_4589_responses_preserves_omitted_nested_optional_class() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_issue_4589_responses_response())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ResponsesClient.new(
                model = "m",
                api_key = "test-key",
                base_url = mock.base_url() + "/v1",
            );
            own result = ai.Agent.new(client = own cl).run(Issue4589Probe_spec("probe")).value;
            _issue_4589_result_label(mock.last_request().path(), result)
        },
    )
}

test "issue_4589_responses_preserves_omitted_nested_optional_class" {
    assert.equal(
        issue_4589_responses_preserves_omitted_nested_optional_class(),
        "/v1/responses|optional-omitted|required-omitted|optional-present|optional-explicit-null",
    )
}

function chat_generic_request_timeout() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.GenericClient.new(
                model = "qwen3",
                base_url = mock.base_url(),
                timeout = baml.time.Duration.from_milliseconds(20),
            );
            own outcome = `turn:${cl.invoke(_chat_input("hi")).terminal_text() ?? ""}` catch_all (e) {
                own timeout: baml.errors.Timeout => `Timeout:${timeout.timeout_type}`,
                _ => `other:${e.to_string()}`,
            };
            `${outcome}`
        },
        response_delay_ms = 200,
    )
}

test "chat_generic_request_timeout" {
    assert.equal(chat_generic_request_timeout(), "Timeout:timeout")
}

// An unset base_url is a hard error, not a silent fallback to api.openai.com.
function chat_generic_requires_base_url() -> string {
    own cl = openai.GenericClient.new(model = "qwen3");
    own resolved = cl.resolved_base_url() catch_all (e) {
        _ => {
            return "rejected";
        },
    };
    resolved
}

test "chat_generic_requires_base_url" {
    assert.equal(chat_generic_requires_base_url(), "rejected")
}

// ─── openai.AzureClient ──────────────────────────────────────────────────────

// The deployment lives in the URL, the api version in the query string, the
// credential in an `api-key` header, and 4096 tokens are injected because the
// caller named no ceiling (sys_llm `azure_defaults_max_tokens_4096`).
function chat_azure_url_auth_and_max_tokens() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.AzureClient.new(
                model = "gpt-4o",
                api_key = "azure-key",
                base_url = mock.base_url(),
            );
            own _ = cl.invoke(_chat_input("hi"));
            own sent = mock.last_request();
            [
                sent.path(),
                sent.query() ?? "-",
                sent.header("api-key") ?? "-",
                sent.header("authorization") ?? "absent",
                `${baml.json.path<int>(sent.json(), ".max_tokens")}`,
                cl.requested_model(),
            ].join("|")
        },
    )
}

test "chat_azure_url_auth_and_max_tokens" {
    assert.equal(
        chat_azure_url_auth_and_max_tokens(),
        "/chat/completions|api-version=2024-10-21|azure-key|absent|4096|gpt-4o",
    )
}

// resource_name + deployment_id build the canonical Azure endpoint.
function chat_azure_deployment_url() -> string {
    own cl = openai.AzureClient.new(
        model = "gpt-4o",
        resource_name = "my-resource",
        deployment_id = "gpt-4o-deploy",
        api_version = "2025-01-01-preview",
    );
    own compat = cl.compat();
    `${compat.base_url}?api-version=${compat.compat_query.get("api-version") ?? "-"}`
}

test "chat_azure_deployment_url" {
    assert.equal(
        chat_azure_deployment_url(),
        "https://my-resource.openai.azure.com/openai/deployments/gpt-4o-deploy?api-version=2025-01-01-preview",
    )
}

// `deployment_id` never defaults to `model`: a deployment is named whatever its
// creator chose, so without base_url or deployment_id there is nothing to call.
function chat_azure_requires_deployment() -> string {
    own cl = openai.AzureClient.new(model = "gpt-4o", resource_name = "my-resource");
    cl.resolved_base_url() catch (e) {
        ai.errors.InvalidRequest => `${e.provider}|${e.detail}`,
    }
}

test "chat_azure_requires_deployment" {
    assert.equal(
        chat_azure_requires_deployment(),
        "azure|openai.AzureClient needs a deployment: set deployment_id to the deployment's name, or base_url to its full URL",
    )
}

// With a deployment_id but no resource_name and no `AZURE_OPENAI_ENDPOINT`, the
// client cannot send — and the error names the endpoint variable, the one the
// official Azure SDKs read. It is a TYPED `ai.errors.InvalidRequest`, so an
// `ai.Fallback` can skip this member rather than abort (see
// `chat_fallback_skips_misconfigured_member`).
//
// A corpus test cannot set environment variables, so the env rung itself is
// covered by the message naming it plus the URL composition asserted above.
function chat_azure_missing_endpoint_names_env() -> string {
    own cl = openai.AzureClient.new(model = "gpt-4o", deployment_id = "gpt-4o");
    cl.resolved_base_url() catch (e) {
        ai.errors.InvalidRequest => `${e.provider}|${e.detail}`,
    }
}

// Registered only when the variable is unset: the fallback chain ends at the
// real environment, so a machine that HAS an Azure endpoint configured would
// (correctly) resolve a URL instead of failing.
testset "azure_unconfigured" {
    if (baml.env.get("AZURE_OPENAI_ENDPOINT") == null) {
        test "missing_endpoint_names_env" {
            own got = chat_azure_missing_endpoint_names_env();
            assert.contains(got, "azure|");
            assert.contains(got, "AZURE_OPENAI_ENDPOINT");
            assert.contains(got, "base_url");
            assert.contains(got, "resource_name")
        }
    } else {
        log.warn(
            "azure_unconfigured::missing_endpoint_names_env not registered: AZURE_OPENAI_ENDPOINT is set",
        )
    }
}

// ─── typed configuration failures ────────────────────────────────────────────
//
// A missing key / bad config must reach the caller as an `ai.errors.Failure`,
// not a `baml.errors.InvalidArgument`. `ai.errors.normalize` classifies every
// raw infrastructure type into a typed Failure (config bugs land in
// `InvalidRequest`), which is exactly what `ai.Fallback` inspects to decide
// whether to try the next member.

function _config_failure_class(own e: ai.errors.RaisedInClient) -> string {
    match (ai.errors.normalize(own e)) {
        borrow f: ai.errors.InvalidRequest => `InvalidRequest/${f.provider}`,
        // Anything else means normalize could not keep an identity — which is
        // precisely what `ai.Fallback` cannot act on.
        _ => "untyped",
    }
}

// `GenericClient.base_url` has no canonical variable to fall through to, so
// this case is deterministic on any machine.
function chat_generic_config_error_survives_normalize() -> string {
    openai.GenericClient.new(model = "m").resolved_base_url() catch_all (e) {
        _ => _config_failure_class(own e),
    }
}

test "chat_generic_config_error_survives_normalize" {
    assert.equal(chat_generic_config_error_survives_normalize(), "InvalidRequest/openai-generic")
}

function chat_azure_config_error_survives_normalize() -> string {
    openai.AzureClient.new(model = "gpt-4o", deployment_id = "gpt-4o").resolved_base_url() catch_all (e) {
        _ => _config_failure_class(own e),
    }
}

function chat_anthropic_config_error_survives_normalize() -> string {
    anthropic.Client.new(
        model = "claude-haiku-4-5",
        api_key = env.BAML_TEST_UNSET_ANTHROPIC_KEY,
    ).resolved_api_key() catch_all (e) { _ => _config_failure_class(own e) }
}

// Both consult a canonical variable as the last rung, so they only fail on a
// machine that has not configured the provider.
testset "config_errors_are_typed" {
    if (baml.env.get("AZURE_OPENAI_ENDPOINT") == null) {
        test "azure" {
            assert.equal(chat_azure_config_error_survives_normalize(), "InvalidRequest/azure")
        }
    } else {
        log.warn("config_errors_are_typed::azure not registered: AZURE_OPENAI_ENDPOINT is set")
    }

    if (baml.env.get("ANTHROPIC_API_KEY") == null) {
        test "anthropic" {
            assert.equal(
                chat_anthropic_config_error_survives_normalize(),
                "InvalidRequest/anthropic",
            )
        }
    } else {
        log.warn("config_errors_are_typed::anthropic not registered: ANTHROPIC_API_KEY is set")
    }
}

// The contract those typed errors buy: a misconfigured member does not abort
// the chain, it is skipped. Before the unification the missing base_url
// normalized to `UnknownError` and `ai.Fallback` stopped there.
function chat_fallback_skips_misconfigured_member() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own broken = openai.GenericClient.new(model = "broken");
            own working = openai.ChatClient.new(
                model = "gpt-4o-mini",
                api_key = "k",
                base_url = mock.base_url(),
            );
            own members: ai.Client[] = [broken, working];
            own chain = ai.clients.Fallback { members: members };
            chain.invoke(_chat_input("hi")).terminal_text() ?? "-"
        },
    )
}

test "chat_fallback_skips_misconfigured_member" {
    assert.equal(chat_fallback_skips_misconfigured_member(), "pong")
}

// The 4096 default is skipped when the caller set max_completion_tokens — the
// engine's rule; sys_llm sent both (sys_llm `azure_max_completion_tokens_forwarded`
// locked in the wrong body).
function chat_azure_skips_default_max_tokens() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own typed = openai.AzureClient.new(
                model = "gpt-4o",
                api_key = "k",
                base_url = mock.base_url(),
                max_completion_tokens = 2048,
            );
            own _ = typed.invoke(_chat_input("hi"));
            own first = mock.last_request().json();
            own removed: baml.json.json = { "max_tokens": null };
            own passthrough = openai.AzureClient.new(
                model = "gpt-4o",
                api_key = "k",
                base_url = mock.base_url(),
                request_body = own removed,
            );
            own _ = passthrough.invoke(_chat_input("hi"));
            own second = mock.last_request().json();
            [
                `${baml.json.path_or<int>(first, ".max_tokens", -1)}`,
                `${baml.json.path<int>(first, ".max_completion_tokens")}`,
                `${baml.json.path_or<int>(second, ".max_tokens", -1)}`,
            ].join("|")
        },
    )
}

test "chat_azure_skips_default_max_tokens" {
    assert.equal(chat_azure_skips_default_max_tokens(), "-1|2048|-1")
}

// ─── openai.OllamaClient / openai.OpenRouterClient ───────────────────────────

// The `/v1` suffix is load-bearing: Ollama serves the OpenAI-compatible API
// only under it, and sys_llm's `:11434` default 404s on every call.
function chat_ollama_defaults() -> string {
    own cl = openai.OllamaClient.new(model = "llama3.2");
    `${cl.resolved_base_url()}|${cl.requested_model()}|${cl.resolved_api_key() ?? "none"}`
}

test "chat_ollama_defaults" {
    assert.equal(
        chat_ollama_defaults(),
        "http://localhost:11434/v1|llama3.2|none",
    )
}

// A `system` message reaches Ollama unchanged (sys_llm rejected the role
// outright), and content collapses to a string.
function chat_ollama_allows_system_role() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.OllamaClient.new(model = "llama3.2", base_url = mock.base_url());
            own _ = cl.invoke(_chat_input("hi"));
            own body = mock.last_request().json();
            baml.json.path<string>(body, ".messages[0].role")
                + "|"
                + baml.json.path<string>(body, ".messages[0].content").trim()
        },
    )
}

test "chat_ollama_allows_system_role" {
    assert.equal(chat_ollama_allows_system_role(), "system|You are terse.")
}

// OpenRouter is bearer auth plus attribution headers through the ordinary
// `headers` option.
function chat_openrouter_request_shape() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.OpenRouterClient.new(
                model = "openai/gpt-4o-mini",
                api_key = "or-key",
                base_url = mock.base_url(),
                headers = { "HTTP-Referer": "https://myapp.com", "X-Title": "My App" },
            );
            own _ = cl.invoke(_chat_input("hi"));
            own sent = mock.last_request();
            [
                sent.header("authorization") ?? "-",
                sent.header("http-referer") ?? "-",
                sent.header("x-title") ?? "-",
                baml.json.path<string>(sent.json(), ".model"),
                cl.requested_model(),
            ].join("|")
        },
    )
}

test "chat_openrouter_request_shape" {
    assert.equal(
        chat_openrouter_request_shape(),
        "Bearer or-key|https://myapp.com|My App|openai/gpt-4o-mini|openai/gpt-4o-mini",
    )
}

// Every wrapper's default base URL and identity, in one place.
function chat_client_identities() -> string {
    [
        openai.ChatClient.new(model = "m").requested_model(),
        openai.GenericClient.new(model = "m").requested_model(),
        openai.AzureClient.new(model = "m").requested_model(),
        openai.OllamaClient.new(model = "m").requested_model(),
        openai.OpenRouterClient.new(model = "m").requested_model(),
    ].join(" ")
}

test "chat_client_identities" {
    assert.equal(
        chat_client_identities(),
        "m m m m m",
    )
}

// ─── error taxonomy ──────────────────────────────────────────────────────────

function _chat_invoke_label(cl: openai.ChatClient, input: ai.ModelTurnInput) -> string {
    own turn = cl.invoke(input) catch_all (e) {
        _ => {
            return _chat_failure_label(own e);
        },
    };
    own _ = turn;
    "no-error"
}

// A 400 must never become a NetworkFailure: it stays an InvalidRequest with
// its status, so a retry judgment can tell a rejection from a transport failure.
function chat_classifies_http_errors() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.error(400, `{"error":{"message":"bad model"}}`),
            root.llm_mock.MockResponse.error(429, `{"error":{"message":"slow down"}}`),
            root.llm_mock.MockResponse.error(503, `{"error":{"message":"overloaded"}}`),
            root.llm_mock.MockResponse.ok(`not json at all`),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            [
                _chat_invoke_label(cl, _chat_input("hi")),
                _chat_invoke_label(cl, _chat_input("hi")),
                _chat_invoke_label(cl, _chat_input("hi")),
                _chat_invoke_label(cl, _chat_input("hi")),
            ].join("|")
        },
    )
}

test "chat_classifies_http_errors" {
    assert.equal(
        chat_classifies_http_errors(),
        "InvalidRequest/400/Safe|RateLimited/Safe|NetworkFailure/Safe|InvalidResponse",
    )
}

// The same discipline on the streaming path: `send_sse` reports a non-2xx as an
// opaque Io error, and the client recovers the status from it rather than
// blanket-wrapping every stream failure as retry-safe.
function chat_stream_classifies_http_errors() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.error(400, `{"error":{"message":"bad model"}}`)],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own stream = cl.invoke_stream(_chat_input("hi")) catch_all (e) {
                _ => {
                    return _chat_failure_label(own e);
                },
            };
            own _ = stream;
            "no-error"
        },
    )
}

test "chat_stream_classifies_http_errors" {
    assert.equal(chat_stream_classifies_http_errors(), "InvalidRequest/400/Safe")
}

// ─── streaming ───────────────────────────────────────────────────────────────

// Text deltas, the finish-reason chunk, the usage chunk that
// `stream_options.include_usage` asks for, and the `[DONE]` sentinel.
function chat_sse_decodes_text_and_usage() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"id":"c","model":"gpt-4o-mini","choices":[{"index":0,"delta":{"role":"assistant","content":"po"}}]}`),
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"content":"ng"}}]}`),
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}`),
            root.llm_mock.sse_data(`{"id":"c","choices":[],"usage":{"prompt_tokens":7,"completion_tokens":2,"total_tokens":9}}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own stream = cl.invoke_stream(_chat_input("Say pong."));
            own deltas: string[] = [];
            while (true) {
                match (stream.next()) {
                    borrow done: ai.stream.Done => {
                        break;
                    },
                    borrow batch: string[] => {
                        for (borrow piece in batch) {
                            deltas.push(piece);
                        }
                        null
                    },
                };
            }
            own turn = stream.final_turn();
            own sent = mock.last_request();
            [
                deltas.join(","),
                turn.terminal_text() ?? "-",
                `${turn.stop_reason}`,
                `${_chat_usage(turn)?.input_tokens ?? -1}/${_chat_usage(turn)?.output_tokens ?? -1}`,
                _chat_top_keys(sent.json()),
                `${baml.json.path_or<bool>(sent.json(), ".stream_options.include_usage", false)}`,
            ].join("|")
        },
    )
}

test "chat_sse_decodes_text_and_usage" {
    assert.equal(
        chat_sse_decodes_text_and_usage(),
        "po,ng|pong|Complete|7/2|model,messages,stream,stream_options|true",
    )
}

// A streamed turn reports the cache split a non-streamed one does:
// prompt_tokens counts the cached share and the cache writes too.
function chat_sse_usage_splits_the_cache() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"id":"c","model":"gpt-4o-mini","choices":[{"index":0,"delta":{"role":"assistant","content":"pong"},"finish_reason":"stop"}]}`),
            root.llm_mock.sse_data(`{"id":"c","choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":20,"prompt_tokens_details":{"cached_tokens":800,"cache_write_tokens":150},"completion_tokens_details":{"reasoning_tokens":5}}}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own u = _chat_usage(cl.invoke_stream(_chat_input("Say pong.")).final_turn());
            `${u?.input_tokens ?? -1}/${u?.cached_input_tokens ?? -1}/${u?.cache_write_input_tokens ?? -1}/${u?.uncached_input_tokens ?? -1}/${u?.output_tokens ?? -1}/${u?.reasoning_tokens ?? -1}`
        },
    )
}

test "chat_sse_usage_splits_the_cache" {
    // input/cached/cache writes/uncached/output/reasoning
    assert.equal(chat_sse_usage_splits_the_cache(), "1000/800/150/50/20/5")
}

// The total request deadline remains active after visible deltas arrive and
// aborts a stalled streaming body with the same typed Timeout as invoke().
function chat_stream_total_timeout_after_delta() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"choices":[{"index":0,"delta":{"content":"po"}}]}`),
            root.llm_mock.sse_data(`{"choices":[{"index":0,"delta":{"content":"ng"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            // The corpus runs every leaf concurrently, so allow 10 seconds of
            // connection headroom and keep the next event past the deadline.
            own cl = openai.ChatClient.new(
                api_key = "k",
                base_url = mock.base_url(),
                timeout = baml.time.Duration.from_milliseconds(10000),
            );
            own stream = cl.invoke_stream(_chat_input("hi"));
            own first = match (stream.next()) {
                borrow batch: string[] => batch.join(""),
                borrow done: ai.stream.Done => "Done",
            };
            own outcome = `${stream.final_turn().terminal_text() ?? ""}` catch_all (e) {
                own timeout: baml.errors.Timeout => `Timeout:${timeout.timeout_type}`,
                _ => `other:${e.to_string()}`,
            };
            `${first}|${outcome}`
        },
        chunk_delay_ms = 60000,
    )
}

test "chat_stream_total_timeout_after_delta" {
    assert.equal(chat_stream_total_timeout_after_delta(), "po|Timeout:timeout")
}

// SSE comment/heartbeat bytes are transport keepalives, not tokens: they must
// not clear TTFT before the first parsed data event arrives.
function chat_stream_heartbeat_does_not_clear_ttft() -> string {
    root.llm_mock.mock_sse_serve(
        [
            ": heartbeat",
            root.llm_mock.sse_data(`{"choices":[{"index":0,"delta":{"content":"pong"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            // The mock sends a heartbeat, then holds the data event for 10s, so
            // only the 20ms TTFT can end this call, however slow the machine is.
            own cl = openai.ChatClient.new(
                api_key = "k",
                base_url = mock.base_url(),
                timeout = ai.LlmTimeoutOptions {
                    timeout: baml.time.Duration.from_milliseconds(15000),
                    first_token_timeout: baml.time.Duration.from_milliseconds(20),
                },
            );
            own outcome = `${cl.invoke_stream(_chat_input("hi")).final_turn().terminal_text() ?? ""}` catch_all (e) {
                own timeout: baml.errors.Timeout => `Timeout:${timeout.timeout_type}:${timeout.duration?.to_milliseconds() ?? -1n}`,
                _ => `other:${e.to_string()}`,
            };
            `${outcome}`
        },
        chunk_delay_ms = 10000,
    )
}

test "chat_stream_heartbeat_does_not_clear_ttft" {
    assert.equal(chat_stream_heartbeat_does_not_clear_ttft(), "Timeout:first_token_timeout:20")
}

// `stream_options` is first-party OpenAI only: a compatible server that does not
// know the field would 400 on it.
function chat_generic_omits_stream_options() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"choices":[{"index":0,"delta":{"content":"ok"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.GenericClient.new(model = "qwen3", base_url = mock.base_url());
            own text = cl.invoke_stream(_chat_input("hi")).final_turn().terminal_text() ?? "-";
            own body = mock.last_request().json();
            text + "|" + _chat_top_keys(body)
        },
    )
}

test "chat_generic_omits_stream_options" {
    assert.equal(chat_generic_omits_stream_options(), "ok|model,messages,stream")
}

function chat_generic_stream_first_token_timeout() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"choices":[{"index":0,"delta":{"content":"ok"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            // The mock holds the first event for 10s, so only the 20ms TTFT can
            // end this call, however slow the machine is.
            own cl = openai.GenericClient.new(
                model = "qwen3",
                base_url = mock.base_url(),
                timeout = ai.LlmTimeoutOptions {
                    timeout: baml.time.Duration.from_milliseconds(15000),
                    first_token_timeout: baml.time.Duration.from_milliseconds(20),
                },
            );
            own outcome = `${cl.invoke_stream(_chat_input("hi")).final_turn().terminal_text() ?? ""}` catch_all (e) {
                own timeout: baml.errors.Timeout => `Timeout:${timeout.timeout_type}:${timeout.duration?.to_milliseconds() ?? -1n}`,
                _ => `other:${e.to_string()}`,
            };
            `${outcome}`
        },
        first_event_delay_ms = 10000,
    )
}

test "chat_generic_stream_first_token_timeout" {
    assert.equal(chat_generic_stream_first_token_timeout(), "Timeout:first_token_timeout:20")
}

// The opposite case: the mock sends the first event right away and the TTFT
// limit is 60s, so only the event can end the wait. Catches a TTFT that fires
// early or on every stream.
function chat_generic_stream_ttft_allows_prompt_first_event() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"choices":[{"index":0,"delta":{"content":"ok"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.GenericClient.new(
                model = "qwen3",
                base_url = mock.base_url(),
                timeout = ai.LlmTimeoutOptions { first_token_timeout: baml.time.Duration.from_milliseconds(60000) },
            );
            own outcome = `${cl.invoke_stream(_chat_input("hi")).final_turn().terminal_text() ?? ""}` catch_all (e) {
                own timeout: baml.errors.Timeout => `Timeout:${timeout.timeout_type}:${timeout.duration?.to_milliseconds() ?? -1n}`,
                _ => `other:${e.to_string()}`,
            };
            `${outcome}`
        },
    )
}

test "chat_generic_stream_ttft_allows_prompt_first_event" {
    assert.equal(chat_generic_stream_ttft_allows_prompt_first_event(), "ok")
}

// Streamed tool calls arrive as id/name once and argument fragments after.
// `ai.stream.Event` cannot carry them to the runner yet (PLAN §6), so they
// are buffered in the decoder and readable when the turn ends — this drives the
// decoder over a real SSE connection and asserts the assembled call.
function chat_sse_assembles_tool_calls() -> json {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data("{\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_7\",\"type\":\"function\",\"function\":{\"name\":\"chat_get_weather\",\"arguments\":\"\"}}]}}]}"),
            root.llm_mock.sse_data("{\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\"}}]}}]}"),
            root.llm_mock.sse_data("{\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"Paris\\\"}\"}}]}}]}"),
            root.llm_mock.sse_data(`{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own decoder = openai.internal.ChatStreamDecoder.new(provider = "openai-chat");
            own request = baml.http.Request {
                method: "POST",
                url: mock.base_url() + "/chat/completions",
                headers: { "content-type": "application/json" },
                body: `{"stream":true}`,
            };
            own sse = baml.http.send_sse(request);
            own stops: string[] = [];
            while (true) {
                match (sse.next()) {
                    null => {
                        break;
                    },
                    borrow batch: string => {
                        for (borrow event in decoder.decode(batch)) {
                            match (event) {
                                borrow meta: ai.stream.TurnMeta => {
                                    if own reason: ai.content.StopReason = meta.stop_reason {
                                        stops.push(`${reason}`);
                                    }
                                    null
                                },
                                _ => null,
                            };
                        }
                        null
                    },
                };
            }
            sse.close();
            own uses = decoder.tool_uses();
            borrow use = uses.at(0);
            {
                "count": uses.length(),
                "id": use?.id,
                "name": use?.name,
                "args": baml.json.from(use?.args),
                "stops": baml.json.from(stops),
            }
        },
    )
}

test "chat_sse_assembles_tool_calls" {
    assert.equal(
        chat_sse_assembles_tool_calls(),
        {
            "count": 1,
            "id": "call_7",
            "name": "chat_get_weather",
            "args": { "city": "Paris" },
            "stops": ["ToolUse"],
        },
    )
}

// ─── through the runner ──────────────────────────────────────────────────────

// The whole path: spec -> prompt -> request -> canned response -> SAP -> value.
function chat_runs_through_the_agent() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(
                model = "gpt-4o-mini",
                api_key = "test-key",
                base_url = mock.base_url(),
            );
            own result = ai.Agent.new(client = own cl).run(ChatEcho_spec("Say pong."));
            result.value
        },
    )
}

test "chat_runs_through_the_agent" {
    assert.equal(chat_runs_through_the_agent(), "pong")
}

// ─── Stage D verifier regressions ────────────────────────────────────────────
//
// One case per confirmed finding in
// `_plan/sys_llm_native/stage-d-findings/V1-chat-family.json`. Each asserts the
// wire or the typed error the finding said was missing.

function ChatDoc_spec(doc: pdf) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatDoc",
        target_function: ChatDoc,
        args: { "doc": doc.clone() },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Summarize ${doc}
    `,
    }
}

function ChatDoc(doc: pdf, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatDoc_spec(doc = doc).call(client = own client, on_event = own on_event)
}

function _chat_doc_input(doc: pdf) -> ai.ModelTurnInput {
    own spec = ChatDoc_spec(doc);
    own toolbox = spec.tools();
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: ai.Journal { log: [] },
        toolbox: own toolbox,
        output_type: own output_type,
    }
}

// Chat completions has NO document-by-URL part — the API's `file` object is
// `{filename, file_data, file_id}`, and `{"type":"input_file","file_url":…}` is
// the Responses API's shape, which this endpoint ignores or rejects. A remote
// PDF is therefore fetched and inlined, exactly like audio. The mock answers the
// media GET first, then the chat POST.
function chat_pdf_url_is_inlined() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.with_headers(
                200,
                "%PDF-1.4",
                { "content-type": "application/pdf" },
            ),
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own doc = baml.media.Pdf.from_url(mock.base_url() + "/doc.pdf", null);
            own _ = cl.invoke(_chat_doc_input(doc));
            own body = mock.last_request().json();
            [
                baml.json.path<string>(body, ".messages[0].content[1].type"),
                baml.json.path<string>(body, ".messages[0].content[1].file.filename"),
                baml.json.path<string>(body, ".messages[0].content[1].file.file_data"),
                baml.json.path_or<string>(body, ".messages[0].content[1].file.file_url", "absent"),
                baml.json.path_or<string>(body, ".messages[0].content[1].file.type", "absent"),
            ].join("|")
        },
    )
}

// The filename is DERIVED from the source (`.../doc.pdf` -> `doc.pdf`), the
// same basename rule the Responses client uses, rather than a constant.
test "chat_pdf_url_is_inlined" {
    assert.equal(
        chat_pdf_url_is_inlined(),
        "file|doc.pdf|data:application/pdf;base64,JVBERi0xLjQ=|absent|absent",
    )
}

// A PDF read from a file holds its content and the file's base name, never
// the path: the filename sent is that name.
function chat_pdf_from_file_is_named() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own doc = baml.media.Pdf.from_file_content("/reports/2026/q3.pdf", "JVBERi0xLjQ=", null);
            own _ = cl.invoke(_chat_doc_input(doc));
            own body = mock.last_request().json();
            [
                baml.json.path<string>(body, ".messages[0].content[1].file.filename"),
                baml.json.path<string>(body, ".messages[0].content[1].file.file_data"),
            ].join("|")
        },
    )
}

test "chat_pdf_from_file_is_named" {
    assert.equal(
        chat_pdf_from_file_is_named(),
        "q3.pdf|data:application/pdf;base64,JVBERi0xLjQ=",
    )
}

// An already-inline PDF takes the same path, and a scheme the client cannot
// fetch is a typed configuration error rather than a blank `file_data`.
function chat_pdf_base64_and_unfetchable() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own inline = baml.media.Pdf.from_base64("JVBERi0xLjQ=", "application/pdf");
            own _ = cl.invoke(_chat_doc_input(inline));
            own body = mock.last_request().json();
            own remote = baml.media.Pdf.from_url("gs://bucket/doc.pdf", null);
            own rejected = cl.invoke(_chat_doc_input(remote)) catch_all (e) {
                _ => {
                    return baml.json.path<string>(
                            body,
                            ".messages[0].content[1].file.file_data",
                        )
                        + "|rejected";
                },
            };
            own _ = rejected;
            "gs-url-accepted"
        },
    )
}

test "chat_pdf_base64_and_unfetchable" {
    assert.equal(
        chat_pdf_base64_and_unfetchable(),
        "data:application/pdf;base64,JVBERi0xLjQ=|rejected",
    )
}

// ─── PDF URL passthrough (`inline_pdf_urls`) ─────────────────────────────────
//
// By default the family fetches a PDF URL and inlines it (above). A client
// built with `inline_pdf_urls = false` sends the URL itself instead, in the
// part the legacy BAML DSL sent under `media_url_handler { pdf "send_url" }`:
// `{"type":"file","file":{"type":"input_file","file_url":…,"filename":…}}`.
// Nothing is fetched, so a request preview can show it. Inline content is
// unaffected by the flag.

// The document's content part, as the request preview renders it.
function _chat_pdf_part(cl: ai.Client, doc: pdf) -> json {
    own request = cl.render(_chat_doc_input(doc));
    baml.json.path<json>(baml.json.parse(request.body), ".messages[0].content[1]")
}

// What a preview of `doc` produces: the content part's JSON, or the error class.
function _chat_pdf_preview(cl: ai.Client, doc: pdf) -> string {
    baml.json.stringify(_chat_pdf_part(cl, doc)) catch_all (e) {
        ai.errors.PreviewUnsupported => "PreviewUnsupported",
        _ => `unexpected: ${e.to_string()}`,
    }
}

function _chat_pdf_generic(inline_pdf_urls: bool) -> openai.GenericClient {
    openai.GenericClient.new(
        model = "qwen3",
        base_url = "http://127.0.0.1:9/v1",
        inline_pdf_urls = inline_pdf_urls,
    )
}

function _chat_pdf_chat(inline_pdf_urls: bool) -> openai.ChatClient {
    openai.ChatClient.new(
        api_key = "k",
        base_url = "http://127.0.0.1:9/v1",
        inline_pdf_urls = inline_pdf_urls,
    )
}

test "chat_pdf_inline_by_default" {
    // The default is unchanged: an inline PDF is `{filename, file_data}` and
    // nothing else, and previewing a URL PDF refuses rather than show a
    // request invoke would not send (invoke downloads it).
    own inline = baml.media.Pdf.from_base64("JVBERi0xLjQ=", "application/pdf");
    own expected = `{"type":"file","file":{"filename":"document.pdf","file_data":"data:application/pdf;base64,JVBERi0xLjQ="}}`;
    assert.equal(
        _chat_pdf_preview(openai.ChatClient.new(api_key = "k"), inline),
        expected,
    );
    assert.equal(
        _chat_pdf_preview(
            openai.GenericClient.new(model = "qwen3", base_url = "http://127.0.0.1:9/v1"),
            inline,
        ),
        expected,
    );
    own remote = baml.media.Pdf.from_url("https://example.com/reports/q3.pdf", null);
    assert.equal(
        _chat_pdf_preview(openai.ChatClient.new(api_key = "k"), remote),
        "PreviewUnsupported",
    );
    assert.equal(
        _chat_pdf_preview(
            openai.GenericClient.new(model = "qwen3", base_url = "http://127.0.0.1:9/v1"),
            remote,
        ),
        "PreviewUnsupported",
    )
}

test "chat_pdf_url_passthrough_generic" {
    // The filename is derived from the URL the same way as the inline form
    // (query stripped), and there is no `file_data` key.
    own doc = baml.media.Pdf.from_url("https://example.com/reports/q3.pdf?sig=abc", null);
    assert.equal(
        _chat_pdf_preview(_chat_pdf_generic(false), doc),
        `{"type":"file","file":{"type":"input_file","file_url":"https://example.com/reports/q3.pdf?sig=abc","filename":"q3.pdf"}}`,
    )
}

test "chat_pdf_url_passthrough_chat" {
    own doc = baml.media.Pdf.from_url("https://example.com/reports/q3.pdf", null);
    assert.equal(
        _chat_pdf_preview(_chat_pdf_chat(false), doc),
        `{"type":"file","file":{"type":"input_file","file_url":"https://example.com/reports/q3.pdf","filename":"q3.pdf"}}`,
    );
    // A scheme the client could not fetch is no obstacle when nothing is fetched.
    own gs = baml.media.Pdf.from_url("gs://bucket/doc.pdf", null);
    assert.equal(
        _chat_pdf_preview(_chat_pdf_chat(false), gs),
        `{"type":"file","file":{"type":"input_file","file_url":"gs://bucket/doc.pdf","filename":"doc.pdf"}}`,
    )
}

test "chat_pdf_url_passthrough_keeps_inline_content" {
    // Content already in the value still goes as `file_data`, without the
    // URL form's extra keys.
    own inline = baml.media.Pdf.from_base64("JVBERi0xLjQ=", "application/pdf");
    own from_file = baml.media.Pdf.from_file_content("/reports/2026/q3.pdf", "JVBERi0xLjQ=", null);
    assert.equal(
        _chat_pdf_preview(_chat_pdf_generic(false), inline),
        `{"type":"file","file":{"filename":"document.pdf","file_data":"data:application/pdf;base64,JVBERi0xLjQ="}}`,
    );
    assert.equal(
        _chat_pdf_preview(_chat_pdf_chat(false), from_file),
        `{"type":"file","file":{"filename":"q3.pdf","file_data":"data:application/pdf;base64,JVBERi0xLjQ="}}`,
    )
}

// The URL part reaches the socket on invoke, and the PDF URL is never fetched:
// the mock answers only the chat POST, and `example.invalid` cannot resolve,
// so a fetch would fail the call.
function chat_pdf_url_passthrough_invoke() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.GenericClient.new(
                model = "qwen3",
                base_url = mock.base_url(),
                inline_pdf_urls = false,
            );
            own doc = baml.media.Pdf.from_url("https://example.invalid/files/report.pdf", null);
            own _ = cl.invoke(_chat_doc_input(doc));
            own sent = mock.last_request();
            own part = baml.json.path<json>(sent.json(), ".messages[0].content[1]");
            [
                `requests=${mock.request_count()}`,
                sent.path(),
                baml.json.stringify(part),
            ]
            .join("|")
        },
    )
}

test "chat_pdf_url_passthrough_invoke" {
    assert.equal(
        chat_pdf_url_passthrough_invoke(),
        `requests=1|/chat/completions|{"type":"file","file":{"type":"input_file","file_url":"https://example.invalid/files/report.pdf","filename":"report.pdf"}}`,
    )
}

// A tool's `parameters` is the caller's verbatim JSON Schema: a `null` in it is
// DATA (`"default": null`, a nullable union member), not an unset option, and
// pruning it changes the schema the model is shown and breaks strict-schema
// servers. The null-pruning pass must not walk into it.
function chat_tool_schema_keeps_nulls() -> json {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own schema = baml.json.to<map<string, unknown>>(
                {
                    "type": "object",
                    "properties": { "x": { "type": ["string", "null"], "default": null } },
                    "required": [],
                },
            );
            own spec = ChatEcho_spec("hi");
            own output_type = spec.output_type();
            own output_type = spec.output_type();
            own ai.FunctionSpec<string> { prompt_template } = spec;
            own input = ai.ModelTurnInput {
                prompt: own prompt_template,
                journal: ai.Journal { log: [] },
                toolbox: ai.tools.Toolbox.new(
                    [
                        ai.tools.raw_tool(
                            name = "nullable_tool",
                            description = "takes a nullable field",
                            input_schema = own schema,
                            handler = (args) -> { "ok" },
                        ),
                    ],
                ),
                output_type: output_type,
            };
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = cl.invoke(input);
            baml.json.path<json>(mock.last_request().json(), ".tools[0].function.parameters")
        },
    )
}

test "chat_tool_schema_keeps_nulls" {
    // Deep equality tells a `null`-valued key from an absent one, so this
    // fails if `"default": null` was pruned.
    assert.equal(
        chat_tool_schema_keeps_nulls(),
        {
            "type": "object",
            "properties": { "x": { "type": ["string", "null"], "default": null } },
            "required": [],
        },
    )
}

// `data: [DONE]` is chat completions' explicit terminator. A connection that
// ends without it lost data, and reporting the partial text as a completed turn
// is silent truncation — `require_terminal` turns it into a typed transport
// failure instead.
function chat_truncated_stream_throws() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"content":"par"}}]}`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own stream = cl.invoke_stream(_chat_input("Say pong."));
            own text = stream.final_turn().terminal_text() catch_all (e) {
                _ => {
                    return _chat_failure_label(own e);
                },
            };
            `no-error/${text ?? "-"}`
        },
    )
}

test "chat_truncated_stream_throws" {
    assert.equal(chat_truncated_stream_throws(), "NetworkFailure/Safe")
}

// A stream that DOES reach `[DONE]` still completes normally — the strict check
// must not fire on a healthy turn (guard against over-correcting).
function chat_terminated_stream_still_completes() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"content":"ok"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            cl.invoke_stream(_chat_input("hi")).final_turn().terminal_text() ?? "-"
        },
    )
}

test "chat_terminated_stream_still_completes" {
    assert.equal(chat_terminated_stream_still_completes(), "ok")
}

// A `${cache(args = args)}` in the prompt is a cache breakpoint on this family:
// `prompt_cache_breakpoint: args` on the content part BEFORE the delimiter.
// OpenAI and Azure OpenAI send it; a message carrying one never collapses to a
// bare string, which would drop it. Every other OpenAI-compatible client drops
// the delimiter and sends the prompt as if it were not there.
function ChatCached_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatCached",
        target_function: ChatCached,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}Follow the rules.${cache(args = { "mode": "explicit" })}${role("user")}Stable. ${cache(args = { "mode": "explicit" })}${question}`,
    }
}

function ChatCached(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatCached_spec(question = question).call(client = own client, on_event = own on_event)
}

function _chat_cached_input() -> ai.ModelTurnInput {
    own spec = ChatCached_spec("hi");
    own toolbox = spec.tools();
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: ai.Journal { log: [] },
        toolbox: own toolbox,
        output_type: own output_type,
    }
}

function chat_cache_delimiter_is_a_breakpoint_on_the_part_before() -> json[] {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = cl.invoke(_chat_cached_input());
            own openai_messages = baml.json.path<json>(mock.last_request().json(), ".messages");
            own azure = openai.AzureClient.new(
                model = "gpt-deployment",
                api_key = "k",
                base_url = mock.base_url(),
            );
            own _ = azure.invoke(_chat_cached_input());
            own azure_messages = baml.json.path<json>(mock.last_request().json(), ".messages");
            // A generic OpenAI-compatible server is not known to take the
            // field: the delimiters are dropped, and the all-text messages
            // collapse to bare strings exactly as they would without them.
            own generic = openai.GenericClient.new(model = "qwen3", base_url = mock.base_url());
            own _ = generic.invoke(_chat_cached_input());
            own generic_messages = baml.json.path<json>(mock.last_request().json(), ".messages");
            [openai_messages, azure_messages, generic_messages]
        },
    )
}

test "chat_cache_delimiter_is_a_breakpoint_on_the_part_before" {
    own got = chat_cache_delimiter_is_a_breakpoint_on_the_part_before();
    own marked: json = [
        {
            "role": "system",
            "content": [
                { "type": "text", "text": "Follow the rules.", "prompt_cache_breakpoint": { "mode": "explicit" } },
            ],
        },
        {
            "role": "user",
            "content": [
                { "type": "text", "text": "Stable.", "prompt_cache_breakpoint": { "mode": "explicit" } },
                { "type": "text", "text": "hi" },
            ],
        },
    ];
    // openai.ChatClient, and openai.AzureClient the same
    assert.equal(got[0], marked);
    assert.equal(got[1], marked);
    own collapsed: json = [
        { "role": "system", "content": "Follow the rules." },
        { "role": "user", "content": "Stable. hi" },
    ];
    assert.equal(got[2], collapsed)
}

// `args` is sent AS WRITTEN, which includes a null nested inside it. The
// body's null-pruning pass exists to drop the CLIENT's unset options — it must
// not reach into `args`, which is why the breakpoint rides a parked, opaque
// subtree until after the prune. A delimiter with nothing before it in its
// message sends no breakpoint. One with null `args` takes the client's default,
// which this client's model (GPT-5.5 or earlier) does not have: it is as if it
// were not written.
function ChatCacheArgs_spec(args: json) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatCacheArgs",
        target_function: ChatCacheArgs,
        args: { "args": args.clone() },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}${cache(args = { "mode": "explicit" })}Rules.${role("user")}Stable.${cache(args = args)} Variable.`,
    }
}

function ChatCacheArgs(args: json, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatCacheArgs_spec(args = args).call(client = own client, on_event = own on_event)
}

class ChatCacheArgsRequest {
    system: json,
    stable: json,
    // whether the reserved parking key reached the wire
    parked: bool,
}

function _chat_cache_args(args: json) -> ChatCacheArgsRequest {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own spec = ChatCacheArgs_spec(args);
            own toolbox = spec.tools();
            own output_type = spec.output_type();
            own ai.FunctionSpec<string> { prompt_template } = spec;
            own _ = cl.invoke(
                ai.ModelTurnInput {
                    prompt: own prompt_template,
                    journal: ai.Journal { log: [] },
                    toolbox: own toolbox,
                    output_type: own output_type,
                },
            );
            own raw = mock.last_request().body;
            own body = mock.last_request().json();
            ChatCacheArgsRequest {
                system: baml.json.path<json>(body, ".messages[0].content"),
                stable: baml.json.path<json>(body, ".messages[1].content[0]"),
                parked: raw.includes("__baml_directives"),
            }
        },
    )
}

test "chat_cache_delimiter_args_as_written" {
    own rules: json = [{ "type": "text", "text": "Rules." }];

    own args: json = { "mode": "explicit", "ttl": null };
    own explicit = _chat_cache_args(args);
    assert.equal(explicit.system, rules);
    own marked: json = {
        "type": "text",
        "text": "Stable.",
        "prompt_cache_breakpoint": { "mode": "explicit", "ttl": null },
    };
    assert.equal(explicit.stable, marked);
    assert.equal(explicit.parked, false);

    own nulled = _chat_cache_args(null);
    assert.equal(nulled.system, rules);
    own unmarked: json = { "type": "text", "text": "Stable. Variable." };
    assert.equal(nulled.stable, unmarked);
    assert.equal(nulled.parked, false)
}

// `${cache()}` takes the client's default: `{"mode": "explicit"}`, the one value
// `prompt_cache_breakpoint` accepts, on GPT-5.6 and later. Every earlier model
// answers 400 to the field, so those get no default and the delimiter sends
// nothing. The list names the OLD families; a model it does not know is
// treated as new. Azure judges its `model` the same way.
function chat_cache_default_by_model() -> map<string, json> {
    own models = [
        "gpt-5.6-luna",
        "gpt-6-sol",
        "gpt-6.1-sol",
        "some-future-model",
        "gpt-5.5",
        "gpt-5.5-pro-2026-04-23",
        "gpt-5-mini",
        "gpt-5",
        "gpt-4o-mini-2024-07-18",
        "gpt-4.1",
        "gpt-4-turbo",
        "gpt-3.5-turbo",
        "o4-mini",
        "o3",
        "chat-latest",
        "ft:gpt-4.1-mini-2025-04-14:acme:support:abc123",
        "ft:gpt-5.6-luna:acme:support:abc123",
        // Bedrock's ids for OpenAI models
        "openai.gpt-5.5",
        "openai.gpt-5.6-luna",
    ];
    own out: map<string, json> = {};
    for (borrow model in models) {
        own chat: ai.Client = openai.ChatClient.new(model = model, api_key = "k");
        own responses: ai.Client = openai.ResponsesClient.new(model = model, api_key = "k");
        own azure: ai.Client = openai.AzureClient.new(model = model, api_key = "k");
        // the three clients share one list
        assert.equal(chat.default_cache_args(), responses.default_cache_args());
        assert.equal(chat.default_cache_args(), azure.default_cache_args());
        own _ = out.set(model, chat.default_cache_args());
    }
    out
}

test "chat_cache_default_by_model" {
    own expected: map<string, json> = {
        "gpt-5.6-luna": { "mode": "explicit" },
        "gpt-6-sol": { "mode": "explicit" },
        "gpt-6.1-sol": { "mode": "explicit" },
        "some-future-model": { "mode": "explicit" },
        "gpt-5.5": null,
        "gpt-5.5-pro-2026-04-23": null,
        "gpt-5-mini": null,
        "gpt-5": null,
        "gpt-4o-mini-2024-07-18": null,
        "gpt-4.1": null,
        "gpt-4-turbo": null,
        "gpt-3.5-turbo": null,
        "o4-mini": null,
        "o3": null,
        "chat-latest": null,
        "ft:gpt-4.1-mini-2025-04-14:acme:support:abc123": null,
        "ft:gpt-5.6-luna:acme:support:abc123": { "mode": "explicit" },
        "openai.gpt-5.5": null,
        "openai.gpt-5.6-luna": { "mode": "explicit" },
    };
    assert.equal(chat_cache_default_by_model(), expected)
}

function ChatCacheDefault_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatCacheDefault",
        target_function: ChatCacheDefault,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}Follow the rules.${cache()}${role("user")}${question}`,
    }
}

function ChatCacheDefault(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatCacheDefault_spec(question = question).call(client = own client, on_event = own on_event)
}

function _chat_default_system(cl: ai.Client) -> json {
    own spec = ChatCacheDefault_spec("hi");
    own toolbox = spec.tools();
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    own request = cl.render(
        ai.ModelTurnInput {
            prompt: own prompt_template,
            journal: ai.Journal { log: [] },
            toolbox: own toolbox,
            output_type: own output_type,
        },
    );
    baml.json.path<json>(baml.json.parse(request.body), ".messages[0].content")
}

test "chat_cache_default_args" {
    own marked: json = [
        { "type": "text", "text": "Follow the rules.", "prompt_cache_breakpoint": { "mode": "explicit" } },
    ];
    own unmarked: json = [{ "type": "text", "text": "Follow the rules." }];
    assert.equal(_chat_default_system(openai.ChatClient.new(model = "gpt-5.6-luna", api_key = "k")), marked);
    assert.equal(_chat_default_system(openai.ChatClient.new(model = "gpt-5.5", api_key = "k")), unmarked);
    own azure_new = openai.AzureClient.new(
        model = "gpt-5.6-luna",
        api_key = "k",
        base_url = "http://localhost:1234/openai/deployments/gpt-5.6-luna",
    );
    assert.equal(_chat_default_system(azure_new), marked);
    own azure_old = openai.AzureClient.new(
        model = "gpt-5.5",
        api_key = "k",
        base_url = "http://localhost:1234/openai/deployments/gpt-5.5",
    );
    assert.equal(_chat_default_system(azure_old), unmarked)
}

// Role metadata is not forwarded onto a content part any more: a key there
// (a `cache_control`, say) no longer reaches the endpoint, where OpenAI
// rejected it.
function ChatRoleMetadata_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatRoleMetadata",
        target_function: ChatRoleMetadata,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system", metadata = { "cache_control": { "type": "ephemeral" } })}Follow the rules.${role("user")}${question}`,
    }
}

function ChatRoleMetadata(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatRoleMetadata_spec(question = question).call(client = own client, on_event = own on_event)
}

function chat_role_metadata_is_not_forwarded() -> json {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own spec = ChatRoleMetadata_spec("hi");
            own journal = ai.Journal {
                log: [
                    ai.events.UserMessage.of(["more"], metadata = { "cache_control": { "type": "ephemeral" } }),
                ],
            };
            own toolbox = spec.tools();
            own output_type = spec.output_type();
            own ai.FunctionSpec<string> { prompt_template } = spec;
            own _ = cl.invoke(
                ai.ModelTurnInput {
                    prompt: own prompt_template,
                    journal: journal,
                    toolbox: own toolbox,
                    output_type: own output_type,
                },
            );
            baml.json.path<json>(mock.last_request().json(), ".messages")
        },
    )
}

test "chat_role_metadata_is_not_forwarded" {
    own expected: json = [
        { "role": "system", "content": [{ "type": "text", "text": "Follow the rules." }] },
        { "role": "user", "content": [{ "type": "text", "text": "hi" }] },
        { "role": "user", "content": "more" },
    ];
    assert.equal(chat_role_metadata_is_not_forwarded(), expected)
}

// Ollama's OpenAI-compatible endpoint cannot read an image URL ("Base64 encoded
// image ✓ / Image URL ✗"), so its client fetches and inlines one. The plain
// OpenAI client still passes the URL straight through.
function chat_ollama_inlines_image_urls() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.with_headers(
                200,
                "PNGDATA",
                { "content-type": "image/png" },
            ),
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
            root.llm_mock.MockResponse.ok(_chat_ok_body()),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own url = mock.base_url() + "/cat.png";
            own ollama = openai.OllamaClient.new(model = "llava", base_url = mock.base_url());
            own _ = ollama.invoke(_chat_vision_input(baml.media.Image.from_url(url, null)));
            own inlined = mock.last_request().json();
            own openai_chat = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = openai_chat.invoke(_chat_vision_input(baml.media.Image.from_url(url, null)));
            own passed_through = baml.json.path<string>(
                mock.last_request().json(),
                ".messages[0].content[1].image_url.url",
            );
            baml.json.path<string>(inlined, ".messages[0].content[1].image_url.url")
                + "|"
                + `${passed_through == url}`
        },
    )
}

test "chat_ollama_inlines_image_urls" {
    assert.equal(
        chat_ollama_inlines_image_urls(),
        "data:image/png;base64,UE5HREFUQQ==|true",
    )
}

// A 429's `Retry-After` is the provider telling us how long to wait;
// `ai.clients.Backoff` honours it over its own computed delay, so the
// classifier has to be given the response headers.
function chat_rate_limit_carries_retry_after() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.with_headers(
                429,
                `{"error":{"message":"slow down"}}`,
                { "retry-after": "3" },
            ),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own turn = cl.invoke(_chat_input("hi")) catch_all (e) {
                _ => {
                    return match (ai.errors.normalize(own e)) {
                        borrow limited: ai.errors.RateLimited => `${limited.retry_after_ms ?? -1}`,
                        _ => "not-rate-limited",
                    };
                },
            };
            own _ = turn;
            "no-error"
        },
    )
}

test "chat_rate_limit_carries_retry_after" {
    assert.equal(chat_rate_limit_carries_retry_after(), "3000")
}

// A tool call whose `arguments` is not valid JSON must not degrade to `{}`: the
// runner would then invoke a real tool with no arguments and nobody would learn
// they were discarded.
function chat_bad_tool_arguments_throw() -> string {
    own canned = "{\"id\":\"c\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"tool_calls\":[{\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"chat_get_weather\",\"arguments\":\"{not json\"}}]},\"finish_reason\":\"tool_calls\"}]}";
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(canned)],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own turn = cl.invoke(_chat_input("weather?")) catch_all (e) {
                _ => {
                    return _chat_failure_label(own e);
                },
            };
            baml.json.stringify(turn.tool_uses().at(0)?.args)
        },
    )
}

test "chat_bad_tool_arguments_throw" {
    assert.equal(chat_bad_tool_arguments_throw(), "ParseFailed")
}

// A streamed refusal arrives in its own `delta.refusal` field, never in
// `content`; without it the turn ends empty and the caller never learns the
// model declined.
function chat_stream_surfaces_refusal() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"role":"assistant","refusal":"I cannot help with that."}}]}`),
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            cl.invoke_stream(_chat_input("something bad")).final_turn().terminal_text() ?? "-"
        },
    )
}

test "chat_stream_surfaces_refusal" {
    assert.equal(chat_stream_surfaces_refusal(), "I cannot help with that.")
}

// A payload that claims to be a chunk but does not decode is data loss, not
// noise: skipping it silently drops whatever text it carried. Anything that is
// not object-shaped (a keepalive, a vendor sentinel) is still ignored.
function chat_stream_rejects_corrupt_chunk() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"content":"a"}}]}`),
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"cont`),
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"content":"b"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own text = cl.invoke_stream(_chat_input("hi")).final_turn().terminal_text()
                catch_all (e) {
                    _ => {
                        return _chat_failure_label(own e);
                    },
                };
            `no-error/${text ?? "-"}`
        },
    )
}

test "chat_stream_rejects_corrupt_chunk" {
    assert.equal(chat_stream_rejects_corrupt_chunk(), "InvalidResponse")
}

// A non-JSON keepalive between chunks is still skipped.
function chat_stream_skips_keepalive() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"content":"a"}}]}`),
            root.llm_mock.sse_data(`OPENROUTER PROCESSING`),
            root.llm_mock.sse_data(`{"id":"c","choices":[{"index":0,"delta":{"content":"b"}}]}`),
            root.llm_mock.sse_data(`[DONE]`),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            cl.invoke_stream(_chat_input("hi")).final_turn().terminal_text() ?? "-"
        },
    )
}

test "chat_stream_skips_keepalive" {
    assert.equal(chat_stream_skips_keepalive(), "ab")
}

// Audio output (reachable through the `request_body` passthrough) carries the
// spoken bytes and their transcript; both used to be dropped. The mime type is
// recovered from the `audio.format` the request asked for, since the response
// does not echo it.
function chat_parses_audio_output() -> string {
    own canned = "{\"id\":\"c\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":null,\"audio\":{\"id\":\"audio_1\",\"data\":\"UE5HREFUQQ==\",\"transcript\":\"hello there\",\"expires_at\":1}},\"finish_reason\":\"stop\"}]}";
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(canned)],
        (mock: root.llm_mock.MockJsonServer) -> {
            own modalities: baml.json.json = {
                "modalities": ["text", "audio"],
                "audio": { "voice": "alloy", "format": "mp3" },
            };
            own cl = openai.ChatClient.new(
                api_key = "k",
                base_url = mock.base_url(),
                request_body = own modalities,
            );
            own turn = cl.invoke(_chat_input("say hi"));
            own media: ai.content.Media[] = [];
            for (borrow block in turn.content) {
                if borrow m: ai.content.Media = block {
                    media.push(m.clone());
                }
            }
            borrow first = media.at(0);
            [
                turn.terminal_text() ?? "-",
                `${media.length()}`,
                first?.kind() ?? "-",
                first?.provider_id ?? "-",
                match (first?.media) {
                    borrow audio: baml.media.Audio => audio.mime_type() ?? "-",
                    _ => "-",
                },
            ].join("|")
        },
    )
}

test "chat_parses_audio_output" {
    assert.equal(
        chat_parses_audio_output(),
        "hello there|1|audio|audio_1|audio/mpeg",
    )
}

// ─── live (opt-in; see ../baml.toml and ../llm_mock/README.md) ────────────
//
// Selected only by `--profile live`, and each leaf is registered only when its
// key is present. Ollama has no leaf: it needs a server running on the machine,
// which CI and a laptop without `ollama serve` do not have.

function live_openai_chat_answers() -> bool {
    own cl = openai.ChatClient.new(model = "gpt-4o-mini", max_tokens = 16);
    own result = ai.Agent.new(client = own cl).run(ChatEcho_spec("Say pong."));
    result.value.trim().length() > 0
}

function live_openai_chat_streams() -> bool {
    own cl = openai.ChatClient.new(model = "gpt-4o-mini", max_tokens = 16);
    own stream = ai.stream.from_spec<string>(
        ChatEcho_spec("Say pong."),
        client = cl,
    );
    stream.final().trim().length() > 0
}

function live_openrouter_answers() -> bool {
    own cl = openai.OpenRouterClient.new(model = "openai/gpt-4o-mini", max_tokens = 16);
    own result = ai.Agent.new(client = own cl).run(ChatEcho_spec("Say pong."));
    result.value.trim().length() > 0
}

testset "live" with testing.Sequential() {
    // Always registered, so a keyless `--profile live -i openai_chat` still
    // selects something.
    test "preconditions" {
        assert.is_true(true)
    }

    if (baml.env.get("OPENAI_API_KEY") != null) {
        test "openai_chat" {
            assert.is_true(live_openai_chat_answers())
        }
        test "openai_chat_stream" {
            assert.is_true(live_openai_chat_streams())
        }
    } else {
        log.warn("live::openai_chat not registered: OPENAI_API_KEY is unset")
    }

    if (baml.env.get("OPENROUTER_API_KEY") != null) {
        test "openrouter" {
            assert.is_true(live_openrouter_answers())
        }
    } else {
        log.warn("live::openrouter not registered: OPENROUTER_API_KEY is unset")
    }
}

// ─── journal content blocks: media in tool results and user turns ─────────────
//
// Chat column of the lowering table (`_chat_lower_block` in chat.baml): a
// `tool` message is text only, so every media kind in a result Degrades into
// a trailing user turn; user turns Accept image, audio and pdf; video has no
// part at all and is Rejected.

function _chat_media_input(media: image | audio | video | pdf) -> ai.ModelTurnInput {
    own spec = ChatEcho_spec("and tomorrow?");
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: root.llm_mock.media_journal("openai-chat/gpt-4o-mini", media),
        toolbox: ai.tools.Toolbox.new([ai.tools.tool(chat_get_weather)]),
        output_type: own output_type,
    }
}

// messages: [system, user, assistant(tool_calls), tool, tool, user(note +
// image), user(text + image)]. Both tool messages keep plain-string content.
function chat_journal_image_degrades() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own _ = cl.invoke(_chat_media_input(root.llm_mock.media_png()));
            own body = mock.last_request().json();
            [
                baml.json.path<string>(body, ".messages[3].content"),
                baml.json.path<string>(body, ".messages[4].tool_call_id"),
                baml.json.path<string>(body, ".messages[4].content"),
                baml.json.path<string>(body, ".messages[5].role"),
                baml.json.path<string>(body, ".messages[5].content[0].text"),
                baml.json.path<string>(body, ".messages[5].content[1].image_url.url"),
                baml.json.path<string>(body, ".messages[6].role"),
                baml.json.path<string>(body, ".messages[6].content[0].text"),
                baml.json.path<string>(body, ".messages[6].content[1].type"),
                baml.json.path_or<string>(body, ".messages[7].role", "absent"),
            ].join("|")
        },
    )
}

test "chat_journal_image_degrades" {
    assert.equal(
        chat_journal_image_degrades(),
        `sunny in SF|call_media|captured:|user|${root.llm_mock.degrade_note("capture")}|data:image/png;base64,SGVsbG8=|user|Screenshot after the tool ran:|image_url|absent`,
    )
}

// messages: [system, user, assistant(tool_calls), tool(placeholder), tool,
// user(note + audio)]: the two `tool` replies stay contiguous and the media
// the first one could not carry follows the second.
function chat_journal_parallel_results_stay_contiguous() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own spec = ChatEcho_spec("and tomorrow?");
            own output_type = spec.output_type();
            own ai.FunctionSpec<string> { prompt_template } = spec;
            own input = ai.ModelTurnInput {
                prompt: own prompt_template,
                journal: root.llm_mock.parallel_media_journal("openai-chat/gpt-4o-mini", root.llm_mock.media_mp3()),
                toolbox: ai.tools.Toolbox.new([ai.tools.tool(chat_get_weather)]),
                output_type: own output_type,
            };
            own _ = cl.invoke(input);
            own body = mock.last_request().json();
            [
                baml.json.path<string>(body, ".messages[3].role"),
                baml.json.path<string>(body, ".messages[3].tool_call_id"),
                baml.json.path<string>(body, ".messages[3].content"),
                baml.json.path<string>(body, ".messages[4].role"),
                baml.json.path<string>(body, ".messages[4].tool_call_id"),
                baml.json.path<string>(body, ".messages[5].role"),
                baml.json.path<string>(body, ".messages[5].content[0].text"),
                baml.json.path<string>(body, ".messages[5].content[1].type"),
                baml.json.path_or<string>(body, ".messages[6].role", "absent"),
            ].join("|")
        },
    )
}

test "chat_journal_parallel_results_stay_contiguous" {
    assert.equal(
        chat_journal_parallel_results_stay_contiguous(),
        `tool|call_media|[audio]|tool|call_text|user|${root.llm_mock.degrade_note("capture")}|input_audio|absent`,
    )
}

function chat_journal_video_rejected() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_chat_ok_body())],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ChatClient.new(api_key = "k", base_url = mock.base_url());
            own clip = baml.media.Video.from_base64("QUJD", "video/mp4");
            own detail = cl.invoke(_chat_media_input(clip)).stop_reason.to_string() catch_all (e) {
                own invalid: ai.errors.InvalidRequest => invalid.detail,
                _ => `unexpected error class: ${e.to_string()}`,
            };
            `${detail}|requests=${mock.request_count()}`
        },
    )
}

test "chat_journal_video_rejected" {
    own got = chat_journal_video_rejected();
    assert.contains(got, "OpenAI Chat Completions has no video input part");
    assert.contains(got, "|requests=0")
}
