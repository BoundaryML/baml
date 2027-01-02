// docs:start example
enum Category {
  Refund
  CancelOrder
  TechnicalSupport
  AccountIssue
  Question
}

/// Fills `ai.FunctionSpec.prompt_template` from a `prompt` template.
function from_prompt(
    own render: (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (output_format: ai.OutputFormat) -> |own render| {
        render(
            ai.Context {
                client: ai.ContextClient {
                    name: "",
                    provider: "",
                    default_role: "user",
                    allowed_roles: ["system", "user", "assistant"],
                },
                tags: {},
                _output_format: output_format,
            },
        )
    }
}

function classify_message_spec(input: string) -> ai.FunctionSpec<Category> {
  ai.FunctionSpec<Category> {
    spec_name: "classify_message",
    target_function: classify_message,
    args: { "input": input },
    default_client: openai.ResponsesClient.new(model = "gpt-4.1-mini", api_key = env.OPENAI_API_KEY),
    toolbox: ai.tools.Toolbox.new([]),
    prompt_template: from_prompt(prompt`
    ${role("system")}
    Classify the support message into one category.
    ${ctx.output_format()}

    ${role("user")}
    ${input}
  `),
  }
}

function classify_message(input: string) -> Category {
  classify_message_spec(input = input).call()
}
// docs:end example
