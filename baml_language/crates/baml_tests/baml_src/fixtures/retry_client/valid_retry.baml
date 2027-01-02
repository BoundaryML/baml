// Retry composes at the client boundary now: the legacy `retry_policy` block
// is removed, and reliability wraps a base client via `ai.Retry.new`.

global BaseClient = openai.ResponsesClient.new(
    model = "gpt-4",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

global MyClient = ai.clients.Retry.new(
    openai.ResponsesClient.new(
        model = "gpt-4",
        api_key = "test-key",
        base_url = "http://localhost:1234",
    ),
    max_attempts = 3,
);

function UseRetryClient_spec(input: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "UseRetryClient",
        target_function: UseRetryClient,
        args: { "input": input },
        default_client: ai.clients.resolve(ai.clients.Retry.new(
            openai.ResponsesClient.new(
                model = "gpt-4",
                api_key = "test-key",
                base_url = "http://localhost:1234",
            ),
            max_attempts = 3,
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`echo ${input}`,
    }
}

function UseRetryClient(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    UseRetryClient_spec(input = input).call(client = own client, on_event = own on_event)
}
