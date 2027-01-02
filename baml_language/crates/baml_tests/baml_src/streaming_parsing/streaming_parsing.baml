// Compiler-corpus coverage for functions that return a stream. This pins both
// primitive and namespaced class return types to the canonical
// `ai.stream.Stream<T>` surface. Runnable provider/SSE and host
// bridge coverage lives in the SDK replay tests; provider-wire prompt coverage
// lives in `prompt_tag_e2e`.

// Never contacted: the URL points at a dead localhost port. The declaration
// only supplies provider/model/key metadata for prompt rendering.
global StreamParseClient = openai.ResponsesClient.new(
    model = "gpt-4o",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

class Doc {
    title: string
    body: string?
    word_count: int
}

function ExtractDoc_spec(input: string) -> ai.FunctionSpec<Doc> {
    ai.FunctionSpec<Doc> {
        spec_name: "ExtractDoc",
        target_function: ExtractDoc,
        args: { "input": input },
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Say hello to ${input}`,
    }
}

function ExtractDoc(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Doc {
    ExtractDoc_spec(input = input).call(client = own client, on_event = own on_event)
}

function SayHello_spec(input: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "SayHello",
        target_function: SayHello,
        args: { "input": input },
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Say hello to ${input}`,
    }
}

function SayHello(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    SayHello_spec(input = input).call(client = own client, on_event = own on_event)
}
