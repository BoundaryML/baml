// OpenAI Structured Outputs (`structured_output = true`) on `openai.ChatClient`
// and `openai.ResponsesClient`, against the shared mock provider in
// ../llm_mock.
//
// Asserted: the strict JSON Schema each request carries, the reading of the
// answer (it must be JSON, with no SAP text repair and no re-ask, and is then
// aligned leniently, as tool arguments are), and the output types rejected
// before anything is sent.
//
// Corpus rules (see ../llm_mock/README.md): every case body is a top-level
// `function`, and the `test` block only asserts. Cross-namespace references
// are `root.`-absolute.

// ─── fixtures ────────────────────────────────────────────────────────────────

enum StructuredMood {
    @sap.Alias(name = "happy")
    Happy
    Sad
}

class StructuredPlace {
    city: string,
}

class StructuredAnswer {
    @sap.Alias(name = "headline")
    title: string,
    mood: StructuredMood,
    note: string?,
    /// Where it happened.
    place: StructuredPlace,
}

function StructuredPick_spec(question: string) -> ai.FunctionSpec<StructuredAnswer> {
    ai.FunctionSpec<StructuredAnswer> {
        spec_name: "StructuredPick",
        target_function: StructuredPick,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${question}\n${ctx.output_format()}`,
    }
}

function StructuredPick(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> StructuredAnswer {
    StructuredPick_spec(question = question).call(client = own client, on_event = own on_event)
}

function StructuredWords_spec(question: string) -> ai.FunctionSpec<string[]> {
    ai.FunctionSpec<string[]> {
        spec_name: "StructuredWords",
        target_function: StructuredWords,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${question}\n${ctx.output_format()}`,
    }
}

function StructuredWords(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string[] {
    StructuredWords_spec(question = question).call(client = own client, on_event = own on_event)
}

function StructuredCounts_spec(question: string) -> ai.FunctionSpec<map<string, int>> {
    ai.FunctionSpec<map<string, int>> {
        spec_name: "StructuredCounts",
        target_function: StructuredCounts,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${question}\n${ctx.output_format()}`,
    }
}

function StructuredCounts(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> map<string, int> {
    StructuredCounts_spec(question = question).call(client = own client, on_event = own on_event)
}

class StructuredPhoto {
    caption: string,
    photo: image,
}

function StructuredPhotoPick_spec(question: string) -> ai.FunctionSpec<StructuredPhoto> {
    ai.FunctionSpec<StructuredPhoto> {
        spec_name: "StructuredPhotoPick",
        target_function: StructuredPhotoPick,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${question}\n${ctx.output_format()}`,
    }
}

function StructuredPhotoPick(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> StructuredPhoto {
    StructuredPhotoPick_spec(question = question).call(client = own client, on_event = own on_event)
}

function _structured_answer_json() -> string {
    `{"headline": "Rain", "mood": "happy", "note": null, "place": {"city": "Oslo"}}`
}

function _structured_chat_body(content: string) -> string {
    own text = baml.json.stringify(content);
    `{"id":"chatcmpl-1","model":"gpt-4o-mini","choices":[{"index":0,"message":{"role":"assistant","content":${text}},"finish_reason":"stop"}]}`
}

function _structured_responses_body(content: string) -> string {
    own text = baml.json.stringify(content);
    `{"id":"resp-1","model":"gpt-4o-mini","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":${text}}]}]}`
}

function _structured_chat_client(mock: root.llm_mock.MockJsonServer, structured: bool) -> openai.ChatClient {
    openai.ChatClient.new(
        model = "gpt-4o-mini",
        api_key = "test-key",
        base_url = mock.base_url(),
        structured_output = structured,
    )
}

function _structured_failure(error: unknown) -> string {
    match (error) {
        borrow f: ai.errors.InvalidRequest => `InvalidRequest: ${f.detail}`,
        borrow f: ai.errors.ParseFailed => `ParseFailed: ${f.message ?? "-"}`,
        borrow f: ai.errors.Refused => "Refused",
        _ => "other",
    }
}

// ─── chat: the request ───────────────────────────────────────────────────────

function structured_chat_request() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(_structured_answer_json()))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own _ = ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredPick_spec("q"));
            own body = mock.last_request().json();
            own format = baml.json.path<json>(body, ".response_format");
            own schema = baml.json.path<json>(format, ".json_schema.schema");
            [
                baml.json.path<string>(format, ".type"),
                baml.json.path<string>(format, ".json_schema.name"),
                `${baml.json.path<bool>(format, ".json_schema.strict")}`,
                baml.json.path<map<string, json>>(schema, ".properties").keys().collect().join(","),
                baml.json.path<string[]>(schema, ".required").join(","),
                `${baml.json.path<bool>(schema, ".additionalProperties")}`,
                baml.json.stringify(baml.json.path<json>(schema, ".properties.note.type")),
                baml.json.path<string[]>(schema, ".properties.mood.enum").join(","),
                // a described `$ref` is wrapped: strict mode rejects keywords beside `$ref`
                baml.json.path<string>(schema, ".properties.place.anyOf[0].$ref"),
                baml.json.path<string>(schema, ".properties.place.description"),
                `${baml.json.path<bool>(schema, ".$defs[\"llm_openai_structured.StructuredPlace\"].additionalProperties")}`,
            ].join("|")
        },
    )
}

test "a chat request carries the strict schema of the output type" {
    assert.equal(
        structured_chat_request(),
        "json_schema|output|true|headline,mood,note,place|headline,mood,note,place|false|[\"string\",\"null\"]|happy,Sad|#/$defs/llm_openai_structured.StructuredPlace|Where it happened.|false",
    )
}

function structured_chat_request_off() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(_structured_answer_json()))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own _ = ai.Agent.new(client = _structured_chat_client(mock, false)).run(StructuredPick_spec("q"));
            baml.json.path_or<string>(mock.last_request().json(), ".response_format.type", "absent")
        },
    )
}

test "without the option a chat request carries no response_format" {
    assert.equal(structured_chat_request_off(), "absent")
}

// ─── chat: the answer ────────────────────────────────────────────────────────

function structured_chat_answer() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(_structured_answer_json()))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own answer = ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredPick_spec("q")).value;
            `${answer.title}|${answer.mood}|${answer.note ?? "null"}|${answer.place.city}`
        },
    )
}

test "a chat answer is read strictly under aliased names" {
    assert.equal(structured_chat_answer(), "Rain|Happy|null|Oslo")
}

// SAP would read this fenced answer; the strict reading does not, and the
// runner does not re-ask: one request, then `ParseFailed`.
function structured_chat_lenient_answer() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.ok(_structured_chat_body("```json\n" + _structured_answer_json() + "\n```")),
            root.llm_mock.MockResponse.ok(_structured_chat_body(_structured_answer_json())),
        ],
        (mock: root.llm_mock.MockJsonServer) -> {
            own outcome = {
                ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredPick_spec("q"));
                "answered"
            } catch_all (e) {
                _ => _structured_failure(e),
            };
            `${mock.request_count()}|${outcome.starts_with("ParseFailed: the structured output does not fit")}`
        },
    )
}

test "a chat answer that is not the schema's JSON fails without a re-ask" {
    assert.equal(structured_chat_lenient_answer(), "1|true")
}

function structured_chat_refusal() -> string {
    own refusal = `{"id":"chatcmpl-1","model":"gpt-4o-mini","choices":[{"index":0,"message":{"role":"assistant","content":null,"refusal":"I can't help with that."},"finish_reason":"stop"}]}`;
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(refusal)],
        (mock: root.llm_mock.MockJsonServer) -> {
            {
                ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredPick_spec("q"));
                "answered"
            } catch_all (e) {
                _ => _structured_failure(e),
            }
        },
    )
}

test "a chat refusal is a refusal, not a parse failure" {
    assert.equal(structured_chat_refusal(), "Refused")
}

// ─── chat: an output type that is not an object ──────────────────────────────

function structured_chat_wrapped() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(`{"value": ["a", "b"]}`))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own words = ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredWords_spec("q")).value;
            own schema = baml.json.path<json>(mock.last_request().json(), ".response_format.json_schema.schema");
            [
                baml.json.path<string[]>(schema, ".required").join(","),
                baml.json.path<string>(schema, ".properties.value.type"),
                words.join("+"),
            ].join("|")
        },
    )
}

test "a list output is sent as the value of an object, and read back out of it" {
    assert.equal(structured_chat_wrapped(), "value|array|a+b")
}

// ─── chat: rejected before sending ───────────────────────────────────────────

function structured_chat_rejects_map() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(`{"value": {}}`))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own outcome = {
                ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredCounts_spec("q"));
                "answered"
            } catch_all (e) {
                _ => _structured_failure(e),
            };
            `${mock.request_count()}|${outcome}`
        },
    )
}

test "a map output is rejected before anything is sent" {
    assert.equal(
        structured_chat_rejects_map(),
        "0|InvalidRequest: structured outputs cannot describe `map<string, int>`: it holds a map, which strict mode has no form for",
    )
}

function structured_chat_rejects_media() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(`{}`))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own outcome = {
                ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredPhotoPick_spec("q"));
                "answered"
            } catch_all (e) {
                _ => _structured_failure(e),
            };
            `${mock.request_count()}|${outcome}`
        },
    )
}

test "an output that can hold media is rejected before anything is sent" {
    assert.contains(structured_chat_rejects_media(), "0|InvalidRequest: structured outputs cannot hold")
    assert.contains(structured_chat_rejects_media(), "it can hold media")
}

function structured_chat_rejects_stream() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(_structured_answer_json()))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own outcome = {
                ai.stream.from_spec<StructuredAnswer>(
                    StructuredPick_spec("q"),
                    client = _structured_chat_client(mock, true),
                ).final();
                "streamed"
            } catch_all (e) {
                _ => _structured_failure(e),
            };
            `${mock.request_count()}|${outcome}`
        },
    )
}

test "streaming with structured outputs is rejected before anything is sent" {
    assert.contains(structured_chat_rejects_stream(), "0|InvalidRequest: structured outputs do not stream yet")
}

// A union member with no JSON form is not in the schema, so media in it does
// not reject the type.
class StructuredBlob {
    bytes: uint8array,
    photo: image,
}

test "media in a union member with no JSON form does not reach the answer" {
    assert.is_true(!ai.internal.reaches_media(reflect.Type.of<StructuredBlob | string>()));
    assert.is_true(ai.internal.reaches_media(reflect.Type.of<StructuredPhoto | string>()))
}

// A `@sap.Skip` field is not in the JSON the model answers with, so media in one
// does not reject the type: the field holds its empty value.
class StructuredSkipsPhoto {
    caption: string,
    @sap.Skip
    thumb: image?,
}

function StructuredSkipsPhotoPick_spec(question: string) -> ai.FunctionSpec<StructuredSkipsPhoto> {
    ai.FunctionSpec<StructuredSkipsPhoto> {
        spec_name: "StructuredSkipsPhotoPick",
        target_function: StructuredSkipsPhotoPick,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${question}\n${ctx.output_format()}`,
    }
}

function StructuredSkipsPhotoPick(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> StructuredSkipsPhoto {
    StructuredSkipsPhotoPick_spec(question = question).call(client = own client, on_event = own on_event)
}

function structured_chat_skipped_media() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(`{"caption": "Sunset"}`))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own answer = ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredSkipsPhotoPick_spec("q")).value;
            own schema = baml.json.path<json>(mock.last_request().json(), ".response_format.json_schema.schema");
            [
                baml.json.path<map<string, json>>(schema, ".properties").keys().collect().join(","),
                answer.caption,
                if (answer.thumb == null) {
                    "null"
                } else {
                    "media"
                },
            ].join("|")
        },
    )
}

test "media in a skipped field does not reject the type" {
    assert.equal(structured_chat_skipped_media(), "caption|Sunset|null")
}

// ─── a type a model writes as its shape ──────────────────────────────────────
//
// `baml.time.Instant` implements `sap.FromLlmOutput` with a string shape: the
// schema asks for a string, and the answer's string becomes an `Instant`.

class StructuredMeeting {
    topic: string,
    at: baml.time.Instant,
}

function StructuredMeetingPick_spec(question: string) -> ai.FunctionSpec<StructuredMeeting> {
    ai.FunctionSpec<StructuredMeeting> {
        spec_name: "StructuredMeetingPick",
        target_function: StructuredMeetingPick,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${question}\n${ctx.output_format()}`,
    }
}

function StructuredMeetingPick(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> StructuredMeeting {
    StructuredMeetingPick_spec(question = question).call(client = own client, on_event = own on_event)
}

function structured_chat_shaped_answer() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(`{"topic": "Sync", "at": "2026-01-01T09:30:00+02:00"}`))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own answer = ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredMeetingPick_spec("q")).value;
            own schema = baml.json.path<json>(mock.last_request().json(), ".response_format.json_schema.schema");
            [
                baml.json.path<string>(schema, ".properties.at.type"),
                answer.topic,
                answer.at.to_string(),
            ].join("|")
        },
    )
}

test "an Instant is asked for as a string and read from the string" {
    assert.equal(structured_chat_shaped_answer(), "string|Sync|2026-01-01T07:30:00Z")
}

function structured_chat_refused_shape() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(`{"topic": "Sync", "at": "next tuesday"}`))],
        (mock: root.llm_mock.MockJsonServer) -> {
            {
                ai.Agent.new(client = _structured_chat_client(mock, true)).run(StructuredMeetingPick_spec("q"));
                "answered"
            } catch_all (e) {
                _ => _structured_failure(e),
            }
        },
    )
}

test "a string the type refuses is a parse failure with the refusal" {
    own outcome = structured_chat_refused_shape();
    assert.is_true(outcome.starts_with("ParseFailed: the structured output does not fit"));
    assert.contains(outcome, "cannot parse \"next tuesday\"")
}

// ─── a value that does not fit ───────────────────────────────────────────────

class StructuredAgenda {
    @sap.Alias(name = "headline")
    title: string,
    meeting: StructuredMeeting,
}

function StructuredAgendaPick_spec(question: string) -> ai.FunctionSpec<StructuredAgenda> {
    ai.FunctionSpec<StructuredAgenda> {
        spec_name: "StructuredAgendaPick",
        target_function: StructuredAgendaPick,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}${question}\n${ctx.output_format()}`,
    }
}

function StructuredAgendaPick(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> StructuredAgenda {
    StructuredAgendaPick_spec(question = question).call(client = own client, on_event = own on_event)
}

/// How a structured answer of `pick`'s type fails when the model writes `answer`.
function structured_chat_misfit<Out>(answer: string, pick: ai.FunctionSpec<Out>) -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_chat_body(answer))],
        (mock: root.llm_mock.MockJsonServer) -> {
            {
                ai.Agent.new(client = _structured_chat_client(mock, true)).run(pick);
                "answered"
            } catch_all (e) {
                _ => _structured_failure(e),
            }
        },
    )
}

function structured_chat_misfit_meeting() -> string {
    structured_chat_misfit(
        `{"headline": "Week", "meeting": {"topic": "Sync", "at": "next tuesday"}}`,
        StructuredAgendaPick_spec("q"),
    )
}

function structured_chat_misfit_mood() -> string {
    structured_chat_misfit(
        `{"headline": "Rain", "mood": "angry", "note": null, "place": {"city": "Oslo"}}`,
        StructuredPick_spec("q"),
    )
}

test "a value that does not fit names where it is" {
    own meeting = structured_chat_misfit_meeting();
    assert.is_true(meeting.starts_with("ParseFailed: the structured output does not fit"));
    assert.contains(meeting, "cannot parse \"next tuesday\"");
    assert.is_true(meeting.ends_with(" at .meeting.at"));
    assert.is_true(structured_chat_misfit_mood().ends_with(" at .mood"))
}

// ─── responses ───────────────────────────────────────────────────────────────

function structured_responses_round_trip() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(_structured_responses_body(_structured_answer_json()))],
        (mock: root.llm_mock.MockJsonServer) -> {
            own cl = openai.ResponsesClient.new(
                model = "gpt-4o-mini",
                api_key = "test-key",
                base_url = mock.base_url(),
                structured_output = true,
            );
            own answer = ai.Agent.new(client = own cl).run(StructuredPick_spec("q")).value;
            own format = baml.json.path<json>(mock.last_request().json(), ".text.format");
            [
                baml.json.path<string>(format, ".type"),
                baml.json.path<string>(format, ".name"),
                `${baml.json.path<bool>(format, ".strict")}`,
                baml.json.path<string[]>(format, ".schema.required").join(","),
                `${answer.title}|${answer.mood}|${answer.place.city}`,
            ].join("|")
        },
    )
}

test "a responses request carries text.format, and its answer is read strictly" {
    assert.equal(
        structured_responses_round_trip(),
        "json_schema|output|true|headline,mood,note,place|Rain|Happy|Oslo",
    )
}
