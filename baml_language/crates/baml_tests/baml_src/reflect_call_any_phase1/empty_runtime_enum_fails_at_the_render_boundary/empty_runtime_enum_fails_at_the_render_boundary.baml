global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function Classify_spec<T>(input: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Classify",
        target_function: Classify<T>,
        args: { "input": input },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Choose a category for ${input}.\n${ctx.output_format()}`,
    }
}

function Classify<T>(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    Classify_spec<T>(input = input).call(client = own client, on_event = own on_event)
}

function Classify_stream<T>(input: string, client: ai.stream.StreamingClient? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<T> {
    ai.stream.from_spec<T>(Classify_spec<T>(input = input), client = client, on_event = own on_event)
}

function Classify_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function Classify_render_prompt<T>(input: string) -> ai.Prompt {
    Classify_spec<T>(input = input).prompt()
}

function main() -> string throws never {
    own t = reflect.Enum.new("Category", []) catch (e) {
        _ => {
            return "constructor threw";
        }
    };
    let type T = t;
    own rendered = Classify_render_prompt<T>("sample") catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code + "|" + e.diagnostics[0].message,
        _ => "wrong render error",
    };
    if (rendered is string) {
        return rendered;
    }
    return "render did not throw";
}

test "empty_runtime_enum_fails_at_the_render_boundary" {
    own result = main();
    assert.is_true(result.starts_with("E0159|"));
    assert.contains(result, "empty enum `Category` cannot be rendered")
}
