// The Claude Code CLI turns --json-schema into a tool input schema, and the
// API rejects any tool schema whose root is not an object. Every output type
// therefore rides an object envelope's `outcome` field.

function CcCount(text: string) -> int {
    client: "claude-code/haiku"
    prompt: `Count ${text}`
}

function CcLabel(text: string) -> string | int {
    client: "claude-code/haiku"
    prompt: `Label ${text}`
}

class CcPoint {
    x: int,
    y: int,
}

function CcPointOf(text: string) -> CcPoint {
    client: "claude-code/haiku"
    prompt: `Point of ${text}`
}

function CcPoints(text: string) -> CcPoint[] {
    client: "claude-code/haiku"
    prompt: `Points of ${text}`
}

function cc_schema(output_type: reflect.Type, with_calls: bool) -> json {
    baml.json.from(
        claude_code.internal.envelope_schema(output_type, with_calls),
    )
}

test "claude_code_scalar_output_schema_root_is_an_object" {
    let schema = cc_schema(CcCount@spec("x").output_type(), false);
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
    let schema = cc_schema(CcLabel@spec("x").output_type(), false);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path_or<json>(schema, ".properties.outcome.anyOf", null) != null,
        true,
    );
}

// A class's $defs lift to the envelope root so its $refs still resolve.
test "claude_code_list_of_classes_output_schema_keeps_defs_at_root" {
    let schema = cc_schema(CcPoints@spec("x").output_type(), false);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path<string>(schema, ".properties.outcome.type"),
        "array",
    );
    assert.equal(
        baml.json.path_or<json>(schema, ".properties.outcome.$defs", null),
        null,
    );
    let defs = baml.json.to<map<string, json>>(baml.json.path<json>(schema, ".$defs"));
    assert.equal(defs.length(), 1);
    assert.equal(
        baml.json.path<string>(schema, ".properties.outcome.items.$ref"),
        "#/$defs/" + defs.keys().collect()[0],
    );
}

test "claude_code_tool_envelope_offers_result_or_calls" {
    let schema = cc_schema(CcPointOf@spec("x").output_type(), true);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path<string>(schema, ".properties.outcome.anyOf[1].required[0]"),
        "calls",
    );
}
