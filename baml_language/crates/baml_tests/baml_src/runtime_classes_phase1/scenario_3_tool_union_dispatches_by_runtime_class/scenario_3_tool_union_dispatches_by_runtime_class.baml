global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function PickAction_spec<T>(context: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "PickAction",
        target_function: PickAction<T>,
        args: { "context": context },
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Pick one action for ${context}.\n${ctx.output_format()}`,
    }
}

function PickAction<T>(context: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    PickAction_spec<T>(context = context).call(client = own client, on_event = own on_event)
}

function PickAction_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function PickAction_render_prompt<T>(context: string) -> ai.Prompt {
    PickAction_spec<T>(context = context).prompt()
}

class ScenarioResult {
    text: string,
    action: baml.json.json,
}

function main() -> ScenarioResult {
    own read_args_t = reflect.Class.new("Tool0Args", { "path": string.type() });
    own read_t = reflect.Class.new(
        "Tool0Action",
        {
            "tool": reflect.Literal.new("filesystem/read_file"),
            "args": read_args_t,
        },
    );
    own search_args_t = reflect.Class.new(
        "Tool1Args",
        { "query": string.type(), "limit": int.type().optional() },
    );
    own search_t = reflect.Class.new(
        "Tool1Action",
        { "tool": reflect.Literal.new("web/search"), "args": search_args_t },
    );
    own action_t = reflect.Union.new([read_t, search_t]);
    let type Action = action_t;
    let type Read = read_t;
    let type Search = search_t;
    own prompt = PickAction_render_prompt<Action>("read the file").text();
    own action = PickAction_parse<Action>(`{"tool": "filesystem/read_file", "args": {"path": "/tmp/a.txt"}`);

    own branch = "none";
    if (action is Read) {
        branch = "read"
    } else if (action is Search) {
        branch = "search"
    }
    own matched = match (action) {
        Read => "read",
        Search => "search",
        _ => "none",
    };
    borrow args = reflect.Class.get_field<unknown>(action, "args");
    borrow path = reflect.Class.get_field<string>(args, "path");
    borrow tool = reflect.Class.get_field<string>(action, "tool");
    return ScenarioResult {
        text: prompt
            + "\n<RESULT>"
            + branch
            + "|"
            + matched
            + "|"
            + (reflect.Type.of_value(action) == read_t.as_type()).to_string()
            + "|"
            + tool
            + "|"
            + path,
        action: baml.json.from(action),
    };
}

test "scenario_3_tool_union_dispatches_by_runtime_class" {
    own scenario = main();
    own result = scenario.text;
    assert.contains(result, "filesystem/read_file");
    assert.contains(result, "web/search");
    assert.is_true(result.ends_with("<RESULT>read|read|true|filesystem/read_file|/tmp/a.txt"));
    assert.equal(
        scenario.action,
        { "tool": "filesystem/read_file", "args": { "path": "/tmp/a.txt" } },
    )
}
