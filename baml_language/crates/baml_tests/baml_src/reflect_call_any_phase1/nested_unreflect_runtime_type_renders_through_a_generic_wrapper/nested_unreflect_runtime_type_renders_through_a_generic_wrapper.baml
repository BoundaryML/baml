global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
)

class Wrapper<T> {
    value: T,
}

function Extract_spec<T>(input: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Extract",
        target_function: Extract<T>,
        args: { "input": input },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Extract ${input}.\n${ctx.output_format()}`,
    }
}

function Extract<T>(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    Extract_spec<T>(input = input).call(client = own client, on_event = own on_event)
}

function Extract_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function Extract_render_prompt<T>(input: string) -> ai.Prompt {
    Extract_spec<T>(input = input).prompt()
}

function main() -> string {
    own runtime_class = reflect.Class.new(
        "RuntimeTranscript",
        { "speaker": string.type(), "words": reflect.Type.of<string[]>() },
    );
    let type Transcript = runtime_class;
    Extract_render_prompt<Wrapper<Transcript>>("sample").text()
}

test "nested_unreflect_runtime_type_renders_through_a_generic_wrapper" {
    own prompt = main();
    assert.contains(prompt, "value:");
    assert.contains(prompt, "speaker");
    assert.contains(prompt, "words")
}
