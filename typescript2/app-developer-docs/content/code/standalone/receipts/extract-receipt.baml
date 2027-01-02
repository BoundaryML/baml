// docs:start types
class ReceiptItem {
  name: string,
  quantity: int,
  price: float,
}

class Receipt {
  items: ReceiptItem[],
  total: float?,
}
// docs:end types

// docs:start function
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

function extract_receipt_spec(text: string) -> ai.FunctionSpec<Receipt> {
  ai.FunctionSpec<Receipt> {
    spec_name: "extract_receipt",
    target_function: extract_receipt,
    args: { "text": text },
    default_client: openai.ResponsesClient.new(model = "gpt-4.1-mini", api_key = env.OPENAI_API_KEY),
    toolbox: ai.tools.Toolbox.new([]),
    prompt_template: from_prompt(prompt`
    ${role("system")}
    Extract the items and total from the receipt. Use null if the total is missing.
    ${ctx.output_format()}

    ${role("user")}
    ${text}
  `),
  }
}

function extract_receipt(text: string) -> Receipt {
  extract_receipt_spec(text = text).call()
}
// docs:end function
