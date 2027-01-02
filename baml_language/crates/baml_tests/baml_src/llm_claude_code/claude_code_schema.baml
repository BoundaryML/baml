// The Claude Code CLI turns --json-schema into a tool input schema, and the
// API rejects any tool schema whose root is not an object. Every output type
// therefore rides an object envelope's `outcome` field.

function CcCount_spec(text: string) -> ai.FunctionSpec<int> {
    ai.FunctionSpec<int> {
        spec_name: "CcCount",
        target_function: CcCount,
        args: { "text": text },
        default_client: claude_code.ClaudeCodeClient.new(model = "haiku"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Count ${text}`,
    }
}

function CcCount(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> int {
    CcCount_spec(text = text).call(client = own client, on_event = own on_event)
}

function CcLabel_spec(text: string) -> ai.FunctionSpec<string | int> {
    ai.FunctionSpec<string | int> {
        spec_name: "CcLabel",
        target_function: CcLabel,
        args: { "text": text },
        default_client: claude_code.ClaudeCodeClient.new(model = "haiku"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Label ${text}`,
    }
}

function CcLabel(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string | int {
    CcLabel_spec(text = text).call(client = own client, on_event = own on_event)
}

class CcPoint {
    x: int,
    y: int,
}

function CcPointOf_spec(text: string) -> ai.FunctionSpec<CcPoint> {
    ai.FunctionSpec<CcPoint> {
        spec_name: "CcPointOf",
        target_function: CcPointOf,
        args: { "text": text },
        default_client: claude_code.ClaudeCodeClient.new(model = "haiku"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Point of ${text}`,
    }
}

function CcPointOf(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> CcPoint {
    CcPointOf_spec(text = text).call(client = own client, on_event = own on_event)
}

function CcPoints_spec(text: string) -> ai.FunctionSpec<CcPoint[]> {
    ai.FunctionSpec<CcPoint[]> {
        spec_name: "CcPoints",
        target_function: CcPoints,
        args: { "text": text },
        default_client: claude_code.ClaudeCodeClient.new(model = "haiku"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Points of ${text}`,
    }
}

function CcPoints(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> CcPoint[] {
    CcPoints_spec(text = text).call(client = own client, on_event = own on_event)
}

function cc_schema(output_type: reflect.Type, with_calls: bool) -> json {
    baml.json.from(
        claude_code.internal.envelope_schema(output_type, with_calls),
    )
}

test "claude_code_scalar_output_schema_root_is_an_object" {
    own schema = cc_schema(CcCount_spec("x").output_type(), false);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path<string>(schema, ".properties.outcome.type"),
        "integer",
    );
    assert.equal(
        baml.json.stringify(baml.json.path<json>(schema, ".required")),
        "[\"outcome\"]",
    );
}

test "claude_code_union_output_schema_root_is_an_object" {
    own schema = cc_schema(CcLabel_spec("x").output_type(), false);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path_or<json>(schema, ".properties.outcome.anyOf", null) != null,
        true,
    );
}

// A class's $defs lift to the envelope root so its $refs still resolve.
test "claude_code_list_of_classes_output_schema_keeps_defs_at_root" {
    own schema = cc_schema(CcPoints_spec("x").output_type(), false);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path<string>(schema, ".properties.outcome.type"),
        "array",
    );
    assert.equal(
        baml.json.path_or<json>(schema, ".properties.outcome.$defs", null),
        null,
    );
    own defs = baml.json.to<map<string, json>>(baml.json.path<json>(schema, ".$defs"));
    assert.equal(defs.length(), 1);
    assert.equal(
        baml.json.path<string>(schema, ".properties.outcome.items.$ref"),
        "#/$defs/" + defs.keys().collect()[0],
    );
}

test "claude_code_tool_envelope_offers_result_or_calls" {
    own schema = cc_schema(CcPointOf_spec("x").output_type(), true);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path<string>(schema, ".properties.outcome.anyOf[1].required[0]"),
        "calls",
    );
}
