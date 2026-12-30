const TestClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

function Extract_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Extract",
        target_function: Extract<T>,
        args: {},
        default_client: ai.clients.resolve(TestClient),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function Extract<T>(client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> T {
    Extract_spec<T>().call(client = client, on_event = on_event)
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
    let employee = reflect.Class.builder("Employee");
    let pending = employee.type();
    employee.field("name", string.type());
    employee.field("manager", pending.optional());
    let employee_t = employee.build();
    let type Employee = employee_t;
    let prompt = Extract_render_prompt<Employee>().text();
    let value = Extract_parse<Employee>(`{"name":"Ada","manager":{"name":"Grace","manager":null}`);
    let manager = reflect.Class.get_field<unknown>(value, "manager");
    let manager_name = reflect.Class.get_field<string>(manager, "name");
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
    let scenario = main();
    let result = scenario.text;
    assert.contains(result, "Employee");
    assert.is_true(result.ends_with("<RESULT>Grace|true"));
    assert.equal(scenario.value, { "name": "Ada", "manager": { "name": "Grace", "manager": null } })
}
