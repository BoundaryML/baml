// `sap.FromLlmOutput`: a type a model writes as another type, its `Shape`.
//
// What a model is shown (the output format, `baml.json.schema`) and how its
// answer is read (`sap.parse`, `sap.coerce`, running a spec) agree:
// both use the shape. A type's `@description` is the hint the model sees.
// Structured outputs and tool arguments are covered in their own namespaces
// (`llm_openai_structured`, `llm_tool_arguments`).
//
// Parsing and prompt rendering never contact the client below. Per the corpus
// convention every case body is a top-level `function` and the `test` block
// only asserts.

global LlmOutputTestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function make_llm_output_test_client() -> ai.Client {
    openai.ResponsesClient.new(
        model = "gpt-4o-mini",
        api_key = "test-key",
        base_url = "http://localhost:1234",
    )
}

// ─── the time types ──────────────────────────────────────────────────────────

class LlmOutputEvent {
    title: string,
    /// When it starts.
    starts_at: baml.time.Instant,
    ends_at: baml.time.Instant?,
}

function LlmOutputExtractEvent_spec(text: string) -> ai.FunctionSpec<LlmOutputEvent> {
    ai.FunctionSpec<LlmOutputEvent> {
        spec_name: "LlmOutputExtractEvent",
        target_function: LlmOutputExtractEvent,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractEvent(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputEvent {
    LlmOutputExtractEvent_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractEvent_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractEvent_spec(text = text).prompt()
}

function llm_output_event_prompt() -> string {
    LlmOutputExtractEvent_render_prompt("x").text()
}

test "the output format asks for an Instant as a string, with its hint" {
    assert.equal(
        llm_output_event_prompt(),
        "[system]\nx\nAnswer in JSON using this schema:\n{\n  title: string,\n  /// When it starts.\n  /// An RFC 3339 timestamp, for example 2026-01-01T00:00:00Z\n  starts_at: string,\n  /// An RFC 3339 timestamp, for example 2026-01-01T00:00:00Z\n  ends_at: string or null,\n}",
    )
}

function LlmOutputExtractInstant_spec(text: string) -> ai.FunctionSpec<baml.time.Instant> {
    ai.FunctionSpec<baml.time.Instant> {
        spec_name: "LlmOutputExtractInstant",
        target_function: LlmOutputExtractInstant,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractInstant(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> baml.time.Instant {
    LlmOutputExtractInstant_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractInstant_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractInstant_spec(text = text).prompt()
}

function LlmOutputExtractDates_spec(text: string) -> ai.FunctionSpec<baml.time.PlainDate[]> {
    ai.FunctionSpec<baml.time.PlainDate[]> {
        spec_name: "LlmOutputExtractDates",
        target_function: LlmOutputExtractDates,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractDates(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> baml.time.PlainDate[] {
    LlmOutputExtractDates_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractDates_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractDates_spec(text = text).prompt()
}

test "a time type at the root is asked for by its hint" {
    assert.equal(
        LlmOutputExtractInstant_render_prompt("x").text(),
        "[system]\nx\nAn RFC 3339 timestamp, for example 2026-01-01T00:00:00Z",
    );
    assert.equal(
        LlmOutputExtractDates_render_prompt("x").text(),
        "[system]\nx\nAnswer with a JSON Array using this schema:\n/// An ISO 8601 date, for example 1979-05-27\nstring[]",
    )
}

class LlmOutputSchedule {
    days: baml.time.PlainDate[],
}

function LlmOutputExtractSchedule_spec(text: string) -> ai.FunctionSpec<LlmOutputSchedule> {
    ai.FunctionSpec<LlmOutputSchedule> {
        spec_name: "LlmOutputExtractSchedule",
        target_function: LlmOutputExtractSchedule,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractSchedule(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputSchedule {
    LlmOutputExtractSchedule_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractSchedule_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractSchedule_spec(text = text).prompt()
}

test "a list of a time type is a list of strings" {
    assert.equal(
        LlmOutputExtractSchedule_render_prompt("x").text(),
        "[system]\nx\nAnswer in JSON using this schema:\n{\n  /// An ISO 8601 date, for example 1979-05-27\n  days: string[],\n}",
    )
}

/// Each way a model may write `written`, read as `T` and written back with
/// `to_string`: bare, quoted, and fenced in markdown after some prose.
function llm_output_reads<T>(written: string) -> string {
    own fenced = "Here it is:\n```json\n\"" + written + "\"\n```";
    [written, `"${written}"`, fenced]
        .map((text: string) -> string { string.from(sap.parse<T>(text)) })
        .join("|")
}

test "sap reads each time type from the string a model writes" {
    assert.equal(
        llm_output_reads<baml.time.Instant>("2026-01-01T00:00:00Z"),
        "2026-01-01T00:00:00Z|2026-01-01T00:00:00Z|2026-01-01T00:00:00Z",
    );
    assert.equal(
        llm_output_reads<baml.time.ZonedDateTime>("2026-03-18T13:04:27-07:00"),
        "2026-03-18T13:04:27-07:00|2026-03-18T13:04:27-07:00|2026-03-18T13:04:27-07:00",
    );
    assert.equal(
        llm_output_reads<baml.time.PlainDateTime>("1979-05-27T07:32:00"),
        "1979-05-27T07:32:00|1979-05-27T07:32:00|1979-05-27T07:32:00",
    );
    assert.equal(
        llm_output_reads<baml.time.PlainDate>("1979-05-27"),
        "1979-05-27|1979-05-27|1979-05-27",
    );
    assert.equal(
        llm_output_reads<baml.time.PlainTime>("07:32:00"),
        "07:32:00|07:32:00|07:32:00",
    )
}

class LlmOutputTimes {
    instant: baml.time.Instant,
    zoned: baml.time.ZonedDateTime,
    local: baml.time.PlainDateTime,
    date: baml.time.PlainDate,
    time: baml.time.PlainTime,
}

function LlmOutputExtractTimes_spec(text: string) -> ai.FunctionSpec<LlmOutputTimes> {
    ai.FunctionSpec<LlmOutputTimes> {
        spec_name: "LlmOutputExtractTimes",
        target_function: LlmOutputExtractTimes,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractTimes(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputTimes {
    LlmOutputExtractTimes_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractTimes_parse(json: string) -> LlmOutputTimes {
    sap.parse<LlmOutputTimes>(json)
}

// Unquoted keys and values, single quotes, and a trailing comma.
function llm_output_sloppy_times() -> string {
    own times = LlmOutputExtractTimes_parse(
        "Sure!\n```json\n{instant: 2026-01-01T00:00:00Z, 'zoned': '2026-03-18T13:04:27-07:00', local: \"1979-05-27T07:32:00\", date: 1979-05-27, time: '07:32:00',}\n```",
    );
    [
        times.instant.to_string(),
        times.zoned.to_string(),
        times.local.to_string(),
        times.date.to_string(),
        times.time.to_string(),
    ]
    .join("|")
}

test "a spec reads every time type from a sloppy answer" {
    assert.equal(
        llm_output_sloppy_times(),
        "2026-01-01T00:00:00Z|2026-03-18T13:04:27-07:00|1979-05-27T07:32:00|1979-05-27|07:32:00",
    )
}

function llm_output_event_schema() -> string {
    own schema = baml.json.schema(LlmOutputEvent.type(), naming = baml.json.Naming.Aliased);
    [
        baml.json.path<string>(schema, ".properties.starts_at.type"),
        baml.json.path<string>(schema, ".properties.starts_at.description"),
        baml.json.stringify(baml.json.path<json>(schema, ".properties.ends_at.type")),
        baml.json.path<string[]>(schema, ".required").join(","),
    ]
    .join("|")
}

test "baml.json.schema describes an Instant field as a string" {
    assert.equal(
        llm_output_event_schema(),
        "string|When it starts.\n\nAn RFC 3339 timestamp, for example 2026-01-01T00:00:00Z|[\"string\",\"null\"]|title,starts_at",
    );
    assert.equal(
        baml.json.stringify(baml.json.schema(reflect.Type.of<baml.time.Instant>())),
        `{"type":"string","description":"An RFC 3339 timestamp, for example 2026-01-01T00:00:00Z"}`,
    )
}

// ─── a user type that is also read from code's JSON ──────────────────────────

/// Developer docs: never shown to a model.
@sap.Description(
    text = "An amount and an ISO 4217 currency code, for example 12.50 USD",
)
class LlmOutputMoney {
    cents: int,
    currency: string,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            LlmOutputMoney {
                cents: baml.json.to<int>(baml.json.field(j, "amount_cents")),
                currency: baml.json.to<string>(baml.json.field(j, "code")),
            }
        }
    }

    implements sap.FromLlmOutput {
        type Shape = string;

        function from_llm_output(shape: string) -> Self throws baml.json.DecodeError {
            own parts = shape.trim().split(" ");
            if (parts.length() != 2) {
                throw baml.json.DecodeError {
                    message: `expected an amount and a currency, got "${shape}"`,
                    path: "",
                };
            }
            own cents = (float.parse(parts[0]) * 100.0).iround() catch (_) {
                _ => throw baml.json.DecodeError {
                    message: `"${parts[0]}" is not an amount`,
                    path: "",
                },
            };
            LlmOutputMoney {
                cents: cents,
                currency: parts[1],
            }
        }
    }
}

class LlmOutputOrder {
    item: string,
    total: LlmOutputMoney,
}

function LlmOutputExtractOrder_spec(text: string) -> ai.FunctionSpec<LlmOutputOrder> {
    ai.FunctionSpec<LlmOutputOrder> {
        spec_name: "LlmOutputExtractOrder",
        target_function: LlmOutputExtractOrder,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractOrder(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputOrder {
    LlmOutputExtractOrder_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractOrder_parse(json: string) -> LlmOutputOrder {
    sap.parse<LlmOutputOrder>(json)
}

function LlmOutputExtractOrder_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractOrder_spec(text = text).prompt()
}

function llm_output_money(money: LlmOutputMoney) -> string {
    `${money.cents} ${money.currency}`
}

function llm_output_money_from_code() -> string {
    llm_output_money(
        baml.json.decode<LlmOutputMoney>(`{"amount_cents": 1250, "code": "USD"}`),
    )
}

function llm_output_money_from_model() -> string {
    llm_output_money(
        LlmOutputExtractOrder_parse(`{"item": "Lamp", "total": "12.50 USD"}`).total,
    )
}

test "code's JSON goes through FromJson and a model's answer through FromLlmOutput" {
    assert.equal(llm_output_money_from_code(), "1250 USD");
    assert.equal(llm_output_money_from_model(), "1250 USD");
    assert.equal(
        llm_output_money(sap.coerce<LlmOutputMoney>("7.25 EUR")),
        "725 EUR",
    )
}

test "the schema and the output format show the shape and the description only" {
    assert.equal(
        baml.json.stringify(baml.json.schema(LlmOutputMoney.type())),
        `{"type":"string","description":"An amount and an ISO 4217 currency code, for example 12.50 USD"}`,
    );
    assert.equal(
        LlmOutputExtractOrder_render_prompt("x").text(),
        "[system]\nx\nAnswer in JSON using this schema:\n{\n  item: string,\n  /// An amount and an ISO 4217 currency code, for example 12.50 USD\n  total: string,\n}",
    )
}

// ─── when from_llm_output throws ─────────────────────────────────────────────

function llm_output_money_or_text(text: string) -> string {
    match (sap.parse<LlmOutputMoney | string>(text)) {
        borrow money: LlmOutputMoney => `money: ${llm_output_money(money)}`,
        borrow other: string => `string: ${other}`,
    }
}

function llm_output_instant_or_text(text: string) -> string {
    match (sap.parse<baml.time.Instant | string>(text)) {
        borrow instant: baml.time.Instant => `instant: ${instant.to_string()}`,
        borrow other: string => `string: ${other}`,
    }
}

test "a refused value moves a union on to its next member" {
    assert.equal(llm_output_money_or_text("12.50 USD"), "money: 1250 USD");
    assert.equal(
        llm_output_money_or_text("twelve bucks"),
        "string: twelve bucks",
    );
    assert.equal(
        llm_output_instant_or_text("2026-01-01T00:00:00Z"),
        "instant: 2026-01-01T00:00:00Z",
    );
    assert.equal(
        llm_output_instant_or_text("next tuesday"),
        "string: next tuesday",
    )
}

function llm_output_refused_parse() -> string {
    own money = sap.parse<LlmOutputMoney>("twelve bucks") catch (e) {
        baml.errors.ParseError => return e.message,
    };
    llm_output_money(money)
}

function llm_output_refused_coerce() -> string {
    own instant = sap.coerce<baml.time.Instant>("next tuesday") catch (e) {
        baml.errors.ParseError => return e.message,
    };
    instant.to_string()
}

test "a refused value with no other member is a ParseError carrying the message" {
    assert.contains(llm_output_refused_parse(), "\"twelve\" is not an amount");
    assert.contains(
        llm_output_refused_coerce(),
        "Instant.parse: cannot parse \"next tuesday\"",
    )
}

/// Each item of `items`, as `instant <timestamp>` or `string <text>`.
function llm_output_instants_or_texts(items: (baml.time.Instant | string)[]) -> string {
    items
        .map((item: baml.time.Instant | string) -> string {
            match (item) {
                borrow instant: baml.time.Instant => `instant ${instant.to_string()}`,
                borrow other: string => `string ${other}`,
            }
        })
        .join(",")
}

// Several refused values in one answer, one of them twice: the parse collects
// every refusal, then reads the answer again once with all of them.
function llm_output_mixed_instants() -> string {
    sap
        .parse<baml.time.Instant[]>(
            `["2026-01-01T00:00:00Z", "next tuesday", "2026-01-02T00:00:00Z", "someday", "2026-01-03T00:00:00Z", "next tuesday"]`,
        )
        .map((instant: baml.time.Instant) -> string {
            instant.to_string()
        })
        .join(",")
}

function llm_output_mixed_instants_or_texts() -> string {
    llm_output_instants_or_texts(
        sap.parse<(baml.time.Instant | string)[]>(
            `["2026-01-01T00:00:00Z", "next tuesday", "2026-01-02T00:00:00Z", "someday", "next tuesday"]`,
        ),
    )
}

test "refused items in a list are dropped, as any list item that does not parse is" {
    assert.equal(
        llm_output_mixed_instants(),
        "2026-01-01T00:00:00Z,2026-01-02T00:00:00Z,2026-01-03T00:00:00Z",
    )
}

// SAP tries each list item first as the union member the item before it was.
// A timestamp is a perfect `string` too, so once a refused item falls to
// `string`, the items after it are read as strings.
test "a refused item in a list of a union falls to string, and so do the items after it" {
    assert.equal(
        llm_output_mixed_instants_or_texts(),
        "instant 2026-01-01T00:00:00Z,string next tuesday,string 2026-01-02T00:00:00Z,string someday,string next tuesday",
    )
}

/// A code is text. A model may write it as a number, which the shape reads as
/// a bigint; `from_llm_output` refuses that reading.
class LlmOutputCode {
    text: string,

    implements sap.FromLlmOutput {
        type Shape = bigint | string;

        function from_llm_output(shape: bigint | string) -> Self throws baml.json.DecodeError {
            match (shape) {
                borrow text: string => LlmOutputCode { text: text },
                borrow digits: bigint => throw baml.json.DecodeError {
                    message: `a code is text, not the number ${digits}`,
                    path: "",
                },
            }
        }
    }
}

function llm_output_codes(text: string) -> string {
    sap
        .parse<LlmOutputCode[]>(text)
        .map((code: LlmOutputCode) -> string { code.text })
        .join(",")
}

test "refusing the number 123 does not refuse the string 123" {
    assert.equal(llm_output_codes(`[123, "123", "A-7"]`), "123,A-7")
}

// ─── streaming ───────────────────────────────────────────────────────────────

class LlmOutputMeeting {
    title: string,
    at: baml.time.Instant?,
}

class LlmOutputStrictMeeting {
    title: string,
    at: baml.time.Instant,
}

function LlmOutputExtractMeeting_spec(input: string) -> ai.FunctionSpec<LlmOutputMeeting> {
    ai.FunctionSpec<LlmOutputMeeting> {
        spec_name: "LlmOutputExtractMeeting",
        target_function: LlmOutputExtractMeeting,
        args: { "input": input },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${input}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractMeeting(
    input: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputMeeting {
    LlmOutputExtractMeeting_spec(input = input).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractStrictMeeting_spec(
    input: string,
) -> ai.FunctionSpec<LlmOutputStrictMeeting> {
    ai.FunctionSpec<LlmOutputStrictMeeting> {
        spec_name: "LlmOutputExtractStrictMeeting",
        target_function: LlmOutputExtractStrictMeeting,
        args: { "input": input },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${input}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractStrictMeeting(
    input: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputStrictMeeting {
    LlmOutputExtractStrictMeeting_spec(input = input).call(
        client = own client,
        on_event = own on_event,
    )
}

/// The timestamp arrives split across two chunks.
function llm_output_meeting_chunks() -> string[] {
    [
        "{\"title\": \"Sync\", \"at\": \"2026-01-",
        "01T09:30:00Z\"",
        "}",
    ]
}

// Each partial as `<title>@<at>`, then the final `at`.
function llm_output_stream_meeting() -> string {
    own stream = ai.stream.from_spec<LlmOutputMeeting>(
        LlmOutputExtractMeeting_spec("x"),
        client = root.streaming_partial_parse.ChunkedStreamClient {
            chunks: llm_output_meeting_chunks(),
        },
    );
    own seen: string[] = [];
    while own partial: LlmOutputMeeting = stream.next() {
        seen.push(`${partial.title}@${partial.at?.to_string() ?? "null"}`);
    }
    `${seen.join(",")}|${stream.final().at?.to_string() ?? "null"}`
}

function llm_output_stream_strict_meeting() -> string {
    own stream = ai.stream.from_spec<LlmOutputStrictMeeting>(
        LlmOutputExtractStrictMeeting_spec("x"),
        client = root.streaming_partial_parse.ChunkedStreamClient {
            chunks: llm_output_meeting_chunks(),
        },
    );
    own seen: string[] = [];
    while own partial: LlmOutputStrictMeeting = stream.next() {
        seen.push(`${partial.title}@${partial.at.to_string()}`);
    }
    `${seen.join(",")}|${stream.final().at.to_string()}`
}

test "a half-written timestamp streams as null, then as the full value" {
    assert.equal(
        llm_output_stream_meeting(),
        "Sync@null,Sync@2026-01-01T09:30:00Z,Sync@2026-01-01T09:30:00Z|2026-01-01T09:30:00Z",
    )
}

test "a half-written timestamp in a required field holds back its class" {
    assert.equal(
        llm_output_stream_strict_meeting(),
        "Sync@2026-01-01T09:30:00Z,Sync@2026-01-01T09:30:00Z|2026-01-01T09:30:00Z",
    )
}

// ─── a shape that holds its own type ─────────────────────────────────────────

class LlmOutputTreeShape {
    label: string,
    children: LlmOutputTree[],
}

@sap.Description(text = "A tree of labels")
class LlmOutputTree {
    label: string,
    kids: LlmOutputTree[],

    implements baml.Clone {}

    implements sap.FromLlmOutput {
        type Shape = LlmOutputTreeShape;

        function from_llm_output(shape: LlmOutputTreeShape) -> Self throws never {
            LlmOutputTree {
                label: shape.label.to_upper_case(),
                kids: shape.children.clone(),
            }
        }
    }
}

function LlmOutputExtractTree_spec(text: string) -> ai.FunctionSpec<LlmOutputTree> {
    ai.FunctionSpec<LlmOutputTree> {
        spec_name: "LlmOutputExtractTree",
        target_function: LlmOutputExtractTree,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractTree(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputTree {
    LlmOutputExtractTree_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractTree_parse(json: string) -> LlmOutputTree {
    sap.parse<LlmOutputTree>(json)
}

function LlmOutputExtractTree_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractTree_spec(text = text).prompt()
}

/// Each label of `tree`, depth first, as `from_llm_output` wrote it.
function llm_output_tree_labels(tree: LlmOutputTree) -> string {
    [tree.label]
        .concat(tree.kids.map((kid: LlmOutputTree) -> string {
            llm_output_tree_labels(kid)
        }))
        .join(",")
}

function llm_output_parse_tree() -> string {
    llm_output_tree_labels(LlmOutputExtractTree_parse(
        `{"label": "root", "children": [{"label": "a", "children": []}, {"label": "b", "children": [{"label": "c", "children": []}]}]}`,
    ))
}

/// Where the schema of a tree's children points: back to the shape's definition.
function llm_output_tree_schema_ref() -> string {
    own schema = baml.json.schema(LlmOutputTree.type());
    baml.json.path<string>(
        schema,
        `.$defs["from_llm_output.LlmOutputTreeShape"].properties.children.items.$ref`,
    )
}

test "a shape that holds its own type through a class is built inside out" {
    assert.equal(llm_output_parse_tree(), "ROOT,A,B,C");
    assert.equal(
        LlmOutputExtractTree_render_prompt("x").text(),
        "[system]\nx\nfrom_llm_output.LlmOutputTreeShape {\n  label: string,\n  /// A tree of labels\n  children: from_llm_output.LlmOutputTreeShape[],\n}\n\nAnswer in JSON using this schema:\n/// A tree of labels\nfrom_llm_output.LlmOutputTreeShape",
    );
    assert.equal(
        llm_output_tree_schema_ref(),
        "#/$defs/from_llm_output.LlmOutputTreeShape",
    )
}

/// Its shape holds it again with no class in between: reading the answer as
/// the shape would read it as the shape again, forever.
class LlmOutputLoop {
    text: string,

    implements baml.Clone {}

    implements sap.FromLlmOutput {
        type Shape = LlmOutputLoop | string;

        function from_llm_output(shape: LlmOutputLoop | string) -> Self throws never {
            match (shape) {
                borrow inner: LlmOutputLoop => inner.clone(),
                borrow text: string => LlmOutputLoop { text: text },
            }
        }
    }
}

function llm_output_loop_schema() -> string {
    baml.json.stringify(baml.json.schema(LlmOutputLoop.type())) catch_all (e) {
        own unsupported: baml.errors.Unsupported => `Unsupported: ${unsupported.message}`,
        _ => "another error",
    }
}

function llm_output_loop_parse() -> string {
    own looped = sap.parse<LlmOutputLoop>("hello") catch (e) {
        baml.errors.ParseError => return e.message,
    };
    looped.text
}

function llm_output_loop_coerce() -> string {
    own looped = sap.coerce<LlmOutputLoop[]>(["hello"]) catch (e) {
        baml.errors.ParseError => return e.message,
    };
    looped.length().to_string()
}

test "a shape that holds its own type with no class in between is refused" {
    assert.equal(
        llm_output_loop_parse(),
        "schema-aligned parsing cannot model this type: The sap.FromLlmOutput shape of 'from_llm_output.LlmOutputLoop' holds 'from_llm_output.LlmOutputLoop' itself",
    );
    assert.contains(
        llm_output_loop_coerce(),
        "shape of 'from_llm_output.LlmOutputLoop' holds 'from_llm_output.LlmOutputLoop' itself",
    );
    assert.equal(
        llm_output_loop_schema(),
        "Unsupported: json_schema: the `sap.FromLlmOutput` shape of `from_llm_output.LlmOutputLoop` holds `from_llm_output.LlmOutputLoop` itself",
    )
}

// ─── an enum ─────────────────────────────────────────────────────────────────

enum LlmOutputPriority {
    Low,
    High,
}

implement sap.FromLlmOutput for LlmOutputPriority {
    type Shape = int;

    function from_llm_output(shape: int) -> Self throws never {
        if (shape >= 5) {
            LlmOutputPriority.High
        } else {
            LlmOutputPriority.Low
        }
    }
}

class LlmOutputTicket {
    title: string,
    priority: LlmOutputPriority,
}

function LlmOutputExtractTicket_spec(text: string) -> ai.FunctionSpec<LlmOutputTicket> {
    ai.FunctionSpec<LlmOutputTicket> {
        spec_name: "LlmOutputExtractTicket",
        target_function: LlmOutputExtractTicket,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractTicket(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputTicket {
    LlmOutputExtractTicket_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractTicket_parse(json: string) -> LlmOutputTicket {
    sap.parse<LlmOutputTicket>(json)
}

function LlmOutputExtractTicket_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractTicket_spec(text = text).prompt()
}

function llm_output_ticket() -> string {
    own ticket = LlmOutputExtractTicket_parse(`{"title": "Bug", "priority": 7}`);
    own schema = baml.json.schema(LlmOutputTicket.type());
    `${ticket.priority}|${baml.json.path<string>(schema, ".properties.priority.type")}`
}

test "an enum can be written as its shape too" {
    assert.equal(llm_output_ticket(), "High|integer");
    assert.contains(
        LlmOutputExtractTicket_render_prompt("x").text(),
        "  priority: int,",
    )
}

// ─── a generic type ──────────────────────────────────────────────────────────

function _clone_pair_elem<T>(value: T) -> T {
    match (value) {
        borrow c: baml.Clone => match (own c.clone()) {
            own v: T => v,
            _ => baml.sys.panic("LlmOutputPair: clone returned wrong type"),
        },
        _ => baml.sys.panic("LlmOutputPair: element does not implement baml.Clone"),
    }
}

@sap.Description(text = "Two items, written as a list")
class LlmOutputPair<T> {
    first: T,
    second: T,

    implements sap.FromLlmOutput {
        type Shape = T[];

        function from_llm_output(shape: T[]) -> Self throws baml.json.DecodeError {
            if (shape.length() != 2) {
                throw baml.json.DecodeError {
                    message: `a pair has two items, not ${shape.length()}`,
                    path: "",
                };
            }
            LlmOutputPair {
                first: _clone_pair_elem<T>(shape[0]),
                second: _clone_pair_elem<T>(shape[1]),
            }
        }
    }
}

// A generic class with a shaped field.
class LlmOutputStamped<T> {
    item: T,
    at: baml.time.Instant,
}

class LlmOutputRange {
    ints: LlmOutputPair<int>,
    labels: LlmOutputPair<string?>,
    stamped: LlmOutputStamped<int>,
}

function LlmOutputExtractRange_spec(text: string) -> ai.FunctionSpec<LlmOutputRange> {
    ai.FunctionSpec<LlmOutputRange> {
        spec_name: "LlmOutputExtractRange",
        target_function: LlmOutputExtractRange,
        args: { "text": text },
        default_client: make_llm_output_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${text}\n${ctx.output_format()}`,
    }
}

function LlmOutputExtractRange(
    text: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> LlmOutputRange {
    LlmOutputExtractRange_spec(text = text).call(client = own client, on_event = own on_event)
}

function LlmOutputExtractRange_parse(json: string) -> LlmOutputRange {
    sap.parse<LlmOutputRange>(json)
}

function LlmOutputExtractRange_render_prompt(text: string) -> ai.Prompt {
    LlmOutputExtractRange_spec(text = text).prompt()
}

function llm_output_range(text: string) -> string {
    own range = LlmOutputExtractRange_parse(text) catch (e) {
        baml.errors.ParseError => return e.message,
    };
    [
        `${range.ints.first}-${range.ints.second}`,
        `${range.labels.first ?? "null"}-${range.labels.second ?? "null"}`,
        `${range.stamped.item}@${range.stamped.at.to_string()}`,
    ]
    .join("|")
}

function llm_output_pair_schemas() -> string {
    [
        baml.json.stringify(baml.json.schema(reflect.Type.of<LlmOutputPair<int>>())),
        baml.json.stringify(baml.json.schema(reflect.Type.of<LlmOutputPair<string?>>())),
    ]
    .join("|")
}

test "a generic type is written as its shape at each instantiation" {
    assert.equal(
        LlmOutputExtractRange_render_prompt("x").text(),
        "[system]\nx\nAnswer in JSON using this schema:\n{\n  /// Two items, written as a list\n  ints: int[],\n  /// Two items, written as a list\n  labels: (string or null)[],\n  stamped: {\n    item: int,\n    /// An RFC 3339 timestamp, for example 2026-01-01T00:00:00Z\n    at: string,\n  },\n}",
    );
    assert.equal(
        llm_output_pair_schemas(),
        `{"type":"array","items":{"type":"integer","minimum":-9223372036854775808,"maximum":9223372036854775807},"description":"Two items, written as a list"}|{"type":"array","items":{"type":["string","null"]},"description":"Two items, written as a list"}`,
    );
    assert.equal(
        llm_output_range(
            `{"ints": [1, 2], "labels": ["a", null], "stamped": {"item": 3, "at": "2026-01-01T00:00:00Z"}}`,
        ),
        "1-2|a-null|3@2026-01-01T00:00:00Z",
    );
    assert.contains(
        llm_output_range(
            `{"ints": [1, 2, 3], "labels": ["a", "b"], "stamped": {"item": 3, "at": "2026-01-01T00:00:00Z"}}`,
        ),
        "a pair has two items, not 3",
    )
}
