const TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function Classify<T>(input: string) -> T {
    client: TestClient
    prompt: `Choose a category for ${input}.\n${ctx.output_format()}`
}

function main() -> string {
    let left: reflect.Type = reflect.Enum.new("Category", ["RED", "BLUE"]).as_type();
    let right: reflect.Type = reflect.Enum.new("Category", ["RED", "BLUE"]).as_type();
    let type Left = left;
    let type Right = right;
    let left_prompt = Classify@render_prompt<Left>("sample").text();
    let right_prompt = Classify@render_prompt<Right>("sample").text();
    return (left != right).to_string()
        + "|"
        + (left_prompt == right_prompt).to_string();
}

test "runtime_enum_identity_and_metadata_are_preserved" {
    assert.equal(main(), "true|true")
}
