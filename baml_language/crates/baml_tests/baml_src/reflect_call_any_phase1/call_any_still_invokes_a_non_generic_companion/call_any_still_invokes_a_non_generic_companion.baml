global TestClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

type AnyCallable = reflect.AnyFunction<Returns = unknown, Throws = unknown>;

function Plain_spec(topic: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "Plain",
        target_function: Plain,
        args: { "topic": topic },
        default_client: ai.clients.resolve(TestClient),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        Say ${topic}.
        ${ctx.output_format()}
    `,
    }
}

function Plain(topic: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    Plain_spec(topic = topic).call(client = client, on_event = on_event)
}

function Plain_render_prompt(topic: string) -> ai.Prompt {
    Plain_spec(topic = topic).prompt()
}

function main() -> bool {
    own package = reflect.Package.current();
    own callable = package.get_function<AnyCallable>(
        "root.reflect_call_any_phase1.call_any_still_invokes_a_non_generic_companion.Plain_render_prompt",
    );
    own rendered = reflect.call_any<unknown, unknown>(callable, { "topic": "hello" });
    rendered is ai.Prompt
}

test "call_any_still_invokes_a_non_generic_companion" {
    assert.equal(main(), true)
}
