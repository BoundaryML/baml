// Demo: use Gemini on Vertex AI with GOOGLE_CLOUD_PROJECT and
// GOOGLE_CLOUD_LOCATION set and Application Default Credentials configured.
const Vertex = google.VertexClient.new(model = "gemini-3.5-flash");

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

function GreetVertex_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "GreetVertex",
        target_function: GreetVertex,
        args: { "name": name },
        default_client: Vertex,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`Say hello to ${name} in exactly one short sentence.`),
    }
}

function GreetVertex(name: string, client: ai.Client? = null) -> string {
    GreetVertex_spec(name = name).call(client = client)
}

function main() -> string {
    GreetVertex("BAML")
}
