// docs:start all
// docs:start client
function Fast() -> openai.ResponsesClient {
    openai.ResponsesClient.new(model = "gpt-4o-mini", api_key = env.OPENAI_API_KEY)
}

// docs:end client

// docs:start prompt-helper
/// Fills `ai.FunctionSpec.prompt_template` from a `prompt` template.
function from_prompt(
    own render: (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (output_format: ai.OutputFormat) -> |own render| {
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
// docs:end prompt-helper

// docs:start summarize
function summarize_spec(transcript: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "summarize",
        target_function: summarize,
        args: { "transcript": transcript },
        default_client: Fast(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`
            ${role("system")}
            Summarize this conversation in one sentence.
            ${role("user")}
            ${transcript}
        `),
    }
}

function summarize(transcript: string, own client: ai.Client? = null) -> string {
    summarize_spec(transcript = transcript).call(client = own client)
}

// docs:end summarize

function estimate_tokens(text: string, chars_per_token: int = 4) -> int {
    text.trim().length() / chars_per_token
}

function cost_cents(tokens: int, price_cents_per_mtok: int) -> int {
    tokens * price_cents_per_mtok / 1_000_000
}

// docs:start main
function main() -> string {
    let transcript = "user: Where is my order?\nagent: It shipped on Tuesday.";
    log.info(estimate_tokens(transcript));
    sap.parse<string>("The user asked where their order was; it shipped Tuesday.")
}
// docs:end main
// docs:end all

test "chapter example" {
    assert.equal(
        main(),
        "The user asked where their order was; it shipped Tuesday.",
    )
}
