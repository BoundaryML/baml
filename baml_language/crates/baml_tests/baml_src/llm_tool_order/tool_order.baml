// A provider request lists the tools in the order the function declares them,
// and a tool's parameters in the order its handler declares them. A provider's
// prompt cache covers the tool definitions, so the same declaration must give
// the same bytes: no client sorts, groups or deduplicates the list.
//
// Per the corpus convention every case body is a top-level `function` and the
// `test` block only asserts. Nothing here calls a model: `build_request`
// renders the request.

class ToolOrderZone {
    low: int,
    high: int,
}

enum ToolOrderKind {
    Zeta
    Alpha
}

// The names are out of alphabetical order on purpose, and so are the
// parameters of the first tool.

function tool_order_zulu(zebra: string, apple: ToolOrderZone, mango: ToolOrderKind?) -> string {
    "zulu"
}

function tool_order_alpha(query: string) -> string {
    "alpha"
}

function tool_order_mike(zones: ToolOrderZone[]) -> string {
    "mike"
}

function tool_order_bravo(count: int) -> string {
    "bravo"
}

function ToolOrderAsk_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ToolOrderAsk",
        target_function: ToolOrderAsk,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([ai.tools.tool(tool_order_zulu), ai.tools.tool(tool_order_alpha), ai.tools.tool(tool_order_mike), ai.tools.tool(tool_order_bravo)]),
        prompt_template: root.spec_support.prompt_template`${question}`,
    }
}

function ToolOrderAsk(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ToolOrderAsk_spec(question = question).call(client = own client, on_event = own on_event)
}

global ToolOrderResponses = openai.ResponsesClient.new(
    model = "responses-test",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global ToolOrderChat = openai.ChatClient.new(
    model = "chat-test",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global ToolOrderAnthropic = anthropic.Client.new(
    model = "claude-test",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

global ToolOrderGemini = google.GeminiClient.new(
    model = "gemini-test",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

global ToolOrderVertex = google.VertexClient.new(
    model = "gemini-test",
    project_id = "my-project",
    location = "us-central1",
    api_key = "express-key",
);

global ToolOrderBedrock = aws.BedrockClient.new(
    model = "amazon.test",
    endpoint_url = "http://localhost:1234",
);

/// `names` in the order `body` first writes each one as a JSON string. A name
/// that `body` does not write is reported in place of an order, so a request
/// that drops a tool cannot pass as one that lists it first.
function tool_order_seen(body: string, names: string[]) -> string {
    own text = body;
    own missing = names.filter((name) -> {
        text.index_of(`"${name}"`) == null
    });
    if (missing.length() > 0) {
        return `missing: ${missing.join(",")}`;
    }
    own sorted = names.clone();
    sorted
        .sort_by_key((name) -> {
            match (text.index_of(`"${name}"`)) {
                borrow at: int => at,
                null => baml.sys.panic(`"${name}" was found above`),
            }
        })
        .join(",")
}

/// The order of the declared tools in the request `built_for` sends.
function tool_order_for(built_for: ai.Client) -> string {
    tool_order_seen(
        ToolOrderAsk_spec("hi").build_request(client = built_for).body,
        ["tool_order_alpha", "tool_order_bravo", "tool_order_mike", "tool_order_zulu"],
    )
}

function tool_order_all_clients() -> string[] {
    [
        tool_order_for(ToolOrderResponses),
        tool_order_for(ToolOrderChat),
        tool_order_for(ToolOrderAnthropic),
        tool_order_for(ToolOrderGemini),
        tool_order_for(ToolOrderVertex),
        tool_order_for(ToolOrderBedrock),
    ]
}

test "every provider client lists the tools in declaration order" {
    own declared = "tool_order_zulu,tool_order_alpha,tool_order_mike,tool_order_bravo";
    assert.equal(tool_order_all_clients(), [declared, declared, declared, declared, declared, declared])
}

// A toolbox built at run time is sent in the order of its list too.

function tool_order_of_a_runtime_toolbox() -> string {
    own spec = ai.FunctionSpec<string> {
        ...ToolOrderAsk_spec("hi"),
        toolbox: ai.tools.Toolbox.new(
            [
                ai.tools.tool(tool_order_bravo),
                ai.tools.tool(tool_order_mike),
                ai.tools.tool(tool_order_alpha),
                ai.tools.tool(tool_order_zulu),
            ],
        ),
    };
    tool_order_seen(
        spec.build_request(client = ToolOrderResponses).body,
        ["tool_order_alpha", "tool_order_bravo", "tool_order_mike", "tool_order_zulu"],
    )
}

test "a toolbox built at run time keeps the order of its list" {
    assert.equal(
        tool_order_of_a_runtime_toolbox(),
        "tool_order_bravo,tool_order_mike,tool_order_alpha,tool_order_zulu",
    )
}

// A tool's schema lists its parameters in the handler's parameter order.

function tool_order_parameters() -> string {
    own schema = baml.json.stringify(ai.tools.tool(tool_order_zulu).input_schema);
    tool_order_seen(schema, ["apple", "mango", "zebra"])
}

test "a tool schema lists the parameters in declaration order" {
    assert.equal(tool_order_parameters(), "zebra,apple,mango")
}

// `required` is a list of its own, so its order is pinned apart from the
// order of `properties`. `mango` is in it: a nullable parameter with no
// default is still passed by every call.

function tool_order_required() -> string[] {
    baml.json.path_or<string[]>(
        baml.json.from(ai.tools.tool(tool_order_zulu).input_schema),
        ".required",
        [],
    )
}

test "a tool schema lists the required parameters in declaration order" {
    assert.equal(tool_order_required(), ["zebra", "apple", "mango"])
}

// The fields of a class parameter and the variants of an enum parameter keep
// their declaration order too.

function tool_order_fields_and_variants() -> string[] {
    own schema = baml.json.stringify(ai.tools.tool(tool_order_zulu).input_schema);
    [tool_order_seen(schema, ["high", "low"]), tool_order_seen(schema, ["Alpha", "Zeta"])]
}

test "a tool schema lists class fields and enum variants in declaration order" {
    assert.equal(tool_order_fields_and_variants(), ["low,high", "Zeta,Alpha"])
}

// A name that the body does not write is reported, not ordered.

test "a missing name is reported in place of an order" {
    assert.equal(tool_order_seen("{\"present\": 1}", ["absent", "present"]), "missing: absent")
}

// The same declaration renders the same bytes each time.

function tool_order_renders_the_same_bytes() -> bool {
    own first = ToolOrderAsk_spec("hi").build_request(client = ToolOrderAnthropic).body;
    own second = ToolOrderAsk_spec("hi").build_request(client = ToolOrderAnthropic).body;
    first == second
}

test "the same declaration renders the same request body" {
    assert.is_true(tool_order_renders_the_same_bytes())
}
