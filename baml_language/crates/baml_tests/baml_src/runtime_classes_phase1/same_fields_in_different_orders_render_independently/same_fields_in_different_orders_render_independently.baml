global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function Render_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Render",
        target_function: Render<T>,
        args: {},
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function Render<T>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    Render_spec<T>().call(client = own client, on_event = own on_event)
}

function Render_render_prompt<T>() -> ai.Prompt {
    Render_spec<T>().prompt()
}

function main() -> string {
    own left = reflect.Class.new(
        "SameName",
        { "first": int.type(), "second": string.type() },
    );
    own right = reflect.Class.new(
        "SameName",
        { "second": string.type(), "first": int.type() },
    );
    let type Left = left;
    let type Right = right;
    return Render_render_prompt<Left>().text()
        + "\n<RIGHT>\n"
        + Render_render_prompt<Right>().text()
        + "\n<UNEQUAL>"
        + (left != right).to_string();
}

test "same_fields_in_different_orders_render_independently" {
    own result = main();
    own parts = result.split("\n<RIGHT>\n");
    own left = parts[0];
    own rest = parts[1].split("\n<UNEQUAL>");
    own right = rest[0];
    assert.is_true((left.index_of("first") ?? 999999) < (left.index_of("second") ?? -1));
    assert.is_true((right.index_of("second") ?? 999999) < (right.index_of("first") ?? -1));
    assert.equal(rest[1], "true")
}
