global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function Extract_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Extract",
        target_function: Extract<T>,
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

function Extract<T>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    Extract_spec<T>().call(client = own client, on_event = own on_event)
}

function Extract_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function Extract_render_prompt<T>() -> ai.Prompt {
    Extract_spec<T>().prompt()
}

function main() -> string {
    own t = reflect.Class.new("OneField", { "count": int.type() });
    let type OneField = t;
    own value = Extract_parse<OneField>(`{"count": 4}`);
    own missing = reflect.Class.get_field<int>(value, "absent") catch (e) {
        reflect.errors.CompilationError => {
            e.diagnostics[0].code + ":" + e.diagnostics[0].message
        }
    };
    own wrong = reflect.Class.get_field<string>(value, "count") catch (e) {
        reflect.errors.CompilationError => {
            e.diagnostics[0].code + ":" + e.diagnostics[0].message
        }
    };
    own missing_text = "missing read did not throw";
    if (missing is string) {
        missing_text = missing
    }
    own wrong_text = "wrong read did not throw";
    if (wrong is string) {
        wrong_text = wrong
    }
    return missing_text + "|" + wrong_text;
}

test "get_field_missing_and_wrong_type_throw_compilation_diagnostics" {
    own result = main();
    assert.is_true(result.starts_with("E0001:class `OneField` has no field `absent`|E0001:"));
    assert.contains(result, "field `OneField.count` has type `int`, expected `string`")
}
