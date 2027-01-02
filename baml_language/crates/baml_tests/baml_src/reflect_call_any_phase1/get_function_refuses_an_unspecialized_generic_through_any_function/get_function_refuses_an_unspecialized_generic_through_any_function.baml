global TestClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

type AnyCallable = reflect.AnyFunction<Returns = unknown, Throws = unknown>;

function GenericList_spec<T>(topic: string) -> ai.FunctionSpec<T[]> {
    ai.FunctionSpec<T[]> {
        spec_name: "GenericList",
        target_function: GenericList<T>,
        args: { "topic": topic },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        Return an empty list of ${topic}.
        ${ctx.output_format()}
    `,
    }
}

function GenericList<T>(topic: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T[] {
    GenericList_spec<T>(topic = topic).call(client = own client, on_event = own on_event)
}

function GenericList_render_prompt<T>(topic: string) -> ai.Prompt {
    GenericList_spec<T>(topic = topic).prompt()
}

function main() -> string throws never {
    own package = reflect.Package.current();
    own callable: AnyCallable = package.find_function<AnyCallable>(
        "root.reflect_call_any_phase1.get_function_refuses_an_unspecialized_generic_through_any_function.GenericList_render_prompt",
    ) catch (e) {
        reflect.errors.CompilationError => {
            return e.diagnostics[0].code + "|" + e.diagnostics[0].message;
        },
        _ => {
            return "wrong error";
        },
    } else {
        return "get_function returned null";
    };
    // Unreachable: extraction throws above. `call_dynamic` keeps the
    // same check for any callable that reaches it by another door.
    match (callable) {
        borrow sf: reflect.SharedFunction => {
            sf.call_dynamic({ "topic": "items" }) catch_all (e) {
                _ => {
                    return "call_any threw";
                },
            };
        },
        _ => {},
    }
    "get_function did not throw"
}

test "get_function_refuses_an_unspecialized_generic_through_any_function" {
    own result = main();
    assert.is_true(result.starts_with("E0165|"));
    assert.contains(result, "GenericList_render_prompt");
    assert.contains(result, "cannot be invoked through reflection: its body needs type arguments")
}
