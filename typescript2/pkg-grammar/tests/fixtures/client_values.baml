// Client values: one line, an initializer on the next line, and no semicolon.
global Fast = openai.ResponsesClient.new(model = "gpt-6-luna", api_key = env.OPENAI_API_KEY);

global Later =
    openai.ResponsesClient.new(model = "gpt-6-luna");

global Smart = anthropic.Client.new(model = "claude-sonnet-5-5")

global Reliable = ai.clients.Retry.new(
    inner = Later,
    max_attempts = 3,
);

/// Fills `ai.FunctionSpec.prompt_template` from a `prompt` template.
function from_prompt(
    render: (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (output_format: ai.OutputFormat) -> {
        render(ai.Context {
            client: ai.ContextClient {
                name: "",
                provider: "",
                default_role: "user",
                allowed_roles: ["system", "user", "assistant"],
            },
            tags: {},
            _output_format: output_format,
        })
    }
}

function Ask_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "Ask",
        target_function: Ask,
        args: { "question": question },
        default_client: Reliable,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`Answer briefly: ${question}`),
    }
}

function Ask(question: string) -> string {
    Ask_spec(question).call()
}

test "a spec builds a request" {
    own request = Ask_spec("why").build_request(client = Smart);
    assert.not_null(request)
}
