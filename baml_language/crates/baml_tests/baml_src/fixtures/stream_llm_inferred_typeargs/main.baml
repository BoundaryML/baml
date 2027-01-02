// Call-shape pin for the generic ai.stream constructor. The expected return
// type must infer the stream's `T` without an explicit type argument.

global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function TestFunc_spec(input: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "TestFunc",
        target_function: TestFunc,
        args: { "input": input },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`hi ${input}`,
    }
}

function TestFunc(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    TestFunc_spec(input = input).call(client = own client, on_event = own on_event)
}

function call_stream_inferred() -> ai.stream.Stream<string> {
    ai.stream.from_spec(TestFunc_spec("world"))
}
