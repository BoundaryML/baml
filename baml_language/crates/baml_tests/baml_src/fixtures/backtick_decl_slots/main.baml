// BEP-049 backtick string literals in prompt and expression positions compile
// cleanly and format without error.
//
// `baml fmt` re-indents a multi-line backtick interior to sit one level past the
// surrounding block (like a raw string), but only when that preserves the
// string's auto-dedented (BEP-049 §12) runtime value. This file is already in
// canonical form, so `baml fmt` leaves it unchanged.

global Fast = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
);

// Backtick value in a `prompt_template` (the originally reported crash).
function Greet_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "Greet",
        target_function: Greet,
        args: { "name": name },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        Say hello to ${name}.
    `,
    }
}

function Greet(name: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    Greet_spec(name = name).call(client = own client, on_event = own on_event)
}

function Greet_stream(name: string, client: ai.stream.StreamingClient? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<string> {
    ai.stream.from_spec<string>(Greet_spec(name = name), client = client, on_event = own on_event)
}

function Greet_render_prompt(name: string) -> ai.Prompt {
    Greet_spec(name = name).prompt()
}

function Greet_build_request(name: string, client: ai.Client? = null) -> baml.http.Request {
    Greet_spec(name = name).build_request(client = client)
}

// Backtick value in expression position.
function Header(title: string) -> string {
    `
        # ${title}
    `
}
