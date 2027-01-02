// B-1605 bug 9: every inbound type-bearing value arm must resolve through
// the call-local runtime declaration overlay, including empty containers.

global IdentitySeamsTestClient = openai.ResponsesClient.new(
    model = "unused",
    api_key = "unused",
);

function Extract_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Extract",
        target_function: Extract<T>,
        args: {},
        default_client: openai.ResponsesClient.new(
            model = "unused",
            api_key = "unused",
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

function Check<T>(expected: reflect.Type, document: string) -> bool {
    own direct = sap.parse<T>(document);
    own companion = Extract_parse<T>(document);
    reflect.Type.of_value(direct) == expected
        && reflect.Type.of_value(companion) == expected
        && baml.json.stringify(direct) == baml.json.stringify(companion)
}

class StaticInner {
    x: string,
}

test "runtime_declarations_anchor_through_every_container_seam" {
    own inner = reflect.Class.new("Inner", { "x": string.type() });
    own inner_array = inner.array().as_type();
    own holder_array = reflect.Class.new("HolderArray", { "bs": inner_array }).as_type();
    own holder_map = reflect.Class
        .new(
            "HolderMap",
            { "by_name": reflect.Map.new(string.type(), inner) },
        )
        .as_type();
    own minted_enum = reflect.Enum.new("MintedState", ["Ready", "Done"]);
    own enum_array = minted_enum.array().as_type();

    own compiled_package = reflect.Package.compile({ "compiled.baml": `class CompiledInner { x: string }` });
    own compiled_inner = compiled_package.get_class("root.CompiledInner");
    own compiled_array = compiled_inner.array().as_type();
    own compiled_holder_array = reflect.Class.new("CompiledHolderArray", { "bs": compiled_array }).as_type();
    own compiled_holder_map = reflect.Class
        .new(
            "CompiledHolderMap",
            {
                "by_name": reflect.Map.new(string.type(), compiled_inner),
            },
        )
        .as_type();
    own static_holder = reflect.Class.new("StaticHolder", { "bs": reflect.Type.of<StaticInner[]>() }).as_type();

    own array_ok = {
        let type T = holder_array;
        Check<T>(holder_array, `{"bs":[{"x":"one"}]}`)
    };
    own empty_array_ok = {
        let type T = holder_array;
        Check<T>(holder_array, `{"bs":[]}`)
    };
    own map_ok = {
        let type T = holder_map;
        Check<T>(holder_map, `{"by_name":{"one":{"x":"one"}}}`)
    };
    own enum_ok = {
        let type T = enum_array;
        Check<T>(enum_array, `["Ready","Done"]`)
    };
    own top_level_array_ok = {
        let type T = inner_array;
        Check<T>(inner_array, `[{"x":"one"}]`)
    };
    own compiled_array_ok = {
        let type T = compiled_holder_array;
        Check<T>(compiled_holder_array, `{"bs":[{"x":"one"}]}`)
    };
    own compiled_map_ok = {
        let type T = compiled_holder_map;
        Check<T>(compiled_holder_map, `{"by_name":{"one":{"x":"one"}}}`)
    };
    own static_control_ok = {
        let type T = static_holder;
        Check<T>(static_holder, `{"bs":[{"x":"one"}]}`)
    };

    assert.is_true(array_ok);
    assert.is_true(empty_array_ok);
    assert.is_true(map_ok);
    assert.is_true(enum_ok);
    assert.is_true(top_level_array_ok);
    assert.is_true(compiled_array_ok);
    assert.is_true(compiled_map_ok);
    assert.is_true(static_control_ok)
}
