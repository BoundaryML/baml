// Hand-built `ai.FunctionSpec` values with and without tools. `tools` is
// ordinary data: a literal toolbox of wrapped functions, or a list a function
// returns.

class Answer {
  text: string
}

/// Doubles a number.
function double_it(n: int) -> int {
  n * 2
}

function more_tools() -> ai.tools.Tool[] {
  [ai.tools.tool(double_it, name = "double_named")]
}

function PlainChat_spec(q: string) -> ai.FunctionSpec<string> {
  ai.FunctionSpec<string> {
    spec_name: "PlainChat",
    target_function: PlainChat,
    args: { "q": q },
    default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
    toolbox: ai.tools.Toolbox.new([]),
    prompt_template: root.spec_support.prompt_template`
    Be terse.
    ${q}
    ${ctx.output_format()}
  `,
  }
}

function PlainChat(q: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
  PlainChat_spec(q = q).call(client = own client, on_event = own on_event)
}

function SpecAgent_spec(q: string) -> ai.FunctionSpec<Answer> {
  ai.FunctionSpec<Answer> {
    spec_name: "SpecAgent",
    target_function: SpecAgent,
    args: { "q": q },
    default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
    toolbox: ai.tools.Toolbox.new([ai.tools.tool(double_it)]),
    prompt_template: root.spec_support.prompt_template`
    ${q}
    ${ctx.output_format()}
  `,
  }
}

function SpecAgent(q: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Answer {
  SpecAgent_spec(q = q).call(client = own client, on_event = own on_event)
}

function NamedTools_spec(q: string) -> ai.FunctionSpec<Answer> {
  ai.FunctionSpec<Answer> {
    spec_name: "NamedTools",
    target_function: NamedTools,
    args: { "q": q },
    default_client: anthropic.Client.new(model = "claude-haiku-4-5"),
    toolbox: ai.tools.Toolbox.new(more_tools()),
    prompt_template: root.spec_support.prompt_template`
    ${q}
    ${ctx.output_format()}
  `,
  }
}

function NamedTools(q: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Answer {
  NamedTools_spec(q = q).call(client = own client, on_event = own on_event)
}

function build_spec(q: string) -> ai.FunctionSpec<Answer> {
  SpecAgent_spec(q = q)
}
