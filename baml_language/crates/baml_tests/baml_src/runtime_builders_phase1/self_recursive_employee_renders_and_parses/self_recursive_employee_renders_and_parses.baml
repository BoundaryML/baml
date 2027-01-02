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

class ScenarioResult {
    text: string,
    value: baml.json.json,
}

function main() -> ScenarioResult {
    own employee = reflect.Class.builder("Employee");
    own pending = employee.type();
    employee.field("name", string.type());
    employee.field("manager", pending.optional());
    own employee_t = employee.build();
    let type Employee = employee_t;
    own prompt = Extract_render_prompt<Employee>().text();
    own value = Extract_parse<Employee>(`{"name":"Ada","manager":{"name":"Grace","manager":null}`);
    borrow manager = reflect.Class.get_field<unknown>(value, "manager");
    borrow manager_name = reflect.Class.get_field<string>(manager, "name");
    return ScenarioResult {
        text: prompt
            + "\n<RESULT>"
            + manager_name
            + "|"
            + (pending.resolved() == employee_t.as_type()).to_string(),
        value: baml.json.from(value),
    };
}

test "self_recursive_employee_renders_and_parses" {
    own scenario = main();
    own result = scenario.text;
    assert.contains(result, "Employee");
    assert.is_true(result.ends_with("<RESULT>Grace|true"));
    assert.equal(scenario.value, { "name": "Ada", "manager": { "name": "Grace", "manager": null } })
}
