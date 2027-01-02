// o1-family model names construct clients cleanly alongside standard models.
// Each client handles roles when building its request.

global O1Client = openai.ResponsesClient.new(
    model = "o1",
    api_key = "sk-test",
);

global O1MiniClient = openai.ResponsesClient.new(
    model = "o1-mini",
    api_key = "sk-test",
);

global Gpt4oClient = openai.ResponsesClient.new(
    model = "gpt-4o",
    api_key = "sk-test",
);

function AskO1_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "AskO1",
        target_function: AskO1,
        args: { "question": question },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "o1",
            api_key = "sk-test",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${question}`,
    }
}

function AskO1(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    AskO1_spec(question = question).call(client = own client, on_event = own on_event)
}

function AskGpt4o_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "AskGpt4o",
        target_function: AskGpt4o,
        args: { "question": question },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o",
            api_key = "sk-test",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${question}`,
    }
}

function AskGpt4o(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    AskGpt4o_spec(question = question).call(client = own client, on_event = own on_event)
}
