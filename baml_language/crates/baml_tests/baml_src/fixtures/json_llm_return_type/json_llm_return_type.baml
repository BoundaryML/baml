// Phase 3: Verify that `function F() -> json` compiles end-to-end.
// The rendered prompt must contain "Respond with valid JSON." when
// the template includes `${ctx.output_format()}`.

global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
);

function ExtractAny_spec() -> ai.FunctionSpec<json> {
    ai.FunctionSpec<json> {
        spec_name: "ExtractAny",
        target_function: ExtractAny,
        args: {},
        default_client: ai.clients.resolve(TestClient),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
      Return whatever JSON you like.

      ${ctx.output_format()}
    `,
    }
}

function ExtractAny(client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> json {
    ExtractAny_spec().call(client = client, on_event = on_event)
}
