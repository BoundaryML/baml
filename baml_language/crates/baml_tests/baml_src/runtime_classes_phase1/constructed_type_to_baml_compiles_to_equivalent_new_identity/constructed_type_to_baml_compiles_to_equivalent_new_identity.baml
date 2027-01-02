global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function RoundTrip_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "RoundTrip",
        target_function: RoundTrip<T>,
        args: {},
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function RoundTrip<T>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    RoundTrip_spec<T>().call(client = own client, on_event = own on_event)
}

function RoundTrip_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function RoundTrip_render_prompt<T>() -> ai.Prompt {
    RoundTrip_spec<T>().prompt()
}

function main() -> bool {
    own scores_t = reflect.Map.new(string.type(), int.type().optional());
    own original = reflect.Class.new(
        "RoundTripRecord",
        {
            "kind": reflect.Literal.new("visit"),
            "tags": string.type().array(),
            "scores": scores_t,
        },
    );
    own source = original.to_baml();
    own package = reflect.Package.compile({ "round_trip.baml": source });
    own compiled = package.get_class("root.RoundTripRecord");
    own document = `
        {
                        "kind": "visit",
                        "tags": ["urgent", "review"],
                        "scores": {"priority": 7, "followup": null}
                    }
    `;
    let type Original = original;
    let type Compiled = compiled;
    own original_value = RoundTrip_parse<Original>(document);
    own compiled_value = RoundTrip_parse<Compiled>(document);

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
