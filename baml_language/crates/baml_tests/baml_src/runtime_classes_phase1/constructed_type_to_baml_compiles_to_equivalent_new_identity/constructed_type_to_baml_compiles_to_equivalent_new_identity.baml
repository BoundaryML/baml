const TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function RoundTrip_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "RoundTrip",
        target_function: RoundTrip<T>,
        args: {},
        default_client: ai.clients.resolve(TestClient),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function RoundTrip<T>(client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> T {
    RoundTrip_spec<T>().call(client = client, on_event = on_event)
}

function RoundTrip_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function RoundTrip_render_prompt<T>() -> ai.Prompt {
    RoundTrip_spec<T>().prompt()
}

function main() -> bool {
    let scores_t = reflect.Map.new(string.type(), int.type().optional());
    let original = reflect.Class.new(
        "RoundTripRecord",
        {
            "kind": reflect.Literal.new("visit"),
            "tags": string.type().array(),
            "scores": scores_t,
        },
    );
    let source = original.to_baml();
    let package = reflect.Package.compile({ "round_trip.baml": source });
    let compiled = package.get_class("root.RoundTripRecord");
    let document = `
        {
                        "kind": "visit",
                        "tags": ["urgent", "review"],
                        "scores": {"priority": 7, "followup": null}
                    }
    `;
    let type Original = original;
    let type Compiled = compiled;
    let original_value = RoundTrip_parse<Original>(document);
    let compiled_value = RoundTrip_parse<Compiled>(document);

    return original.as_type() != compiled.as_type()
        && source == compiled.to_baml()
        && RoundTrip_render_prompt<Original>().text() == RoundTrip_render_prompt<Compiled>().text()
        && baml.json.stringify(original_value) == baml.json.stringify(compiled_value)
        && reflect.Type.of_value(original_value) == original.as_type()
        && reflect.Type.of_value(compiled_value) == compiled.as_type();
}

test "constructed_type_to_baml_compiles_to_equivalent_new_identity" {
    assert.equal(main(), true)
}
