enum OfOptionChoice {
    First,
    Second,
}

class OfOptionChild {
    value: string
}

class OfOptionResult {
    choice: OfOptionChoice
    child: OfOptionChild
    attributes: map<string, int>
    nullable: string?
}

function OfAllLegacyOptions_spec() -> ai.FunctionSpec<OfOptionResult> {
    ai.FunctionSpec<OfOptionResult> {
        spec_name: "OfAllLegacyOptions",
        target_function: OfAllLegacyOptions,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format(
        prefix = null,
        or_splitter = " / ",
        enum_value_prefix = "* ",
        hoisted_class_prefix = "type",
        always_hoist_enums = true,
        quote_class_fields = true,
        hoist_classes = true,
        map_style = "angle",
        render_null_as = "nil",
    )}`,
    }
}

function OfAllLegacyOptions(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> OfOptionResult {
    OfAllLegacyOptions_spec().call(client = own client, on_event = own on_event)
}

function OfAllLegacyOptions_render_prompt() -> ai.Prompt {
    OfAllLegacyOptions_spec().prompt()
}

test "declarative output format supports every legacy option" {
    own rendered = OfAllLegacyOptions_render_prompt().text()
    assert.contains(rendered, "output_format_options.OfOptionChoice\n----\n* First\n* Second")
    assert.contains(rendered, "type output_format_options.OfOptionChild {")
    assert.contains(rendered, "type output_format_options.OfOptionResult {")
    assert.contains(rendered, "\"attributes\": map<string, int>,")
    assert.contains(rendered, "\"nullable\": string / nil,")
    assert.is_true(rendered.includes("Answer in JSON") == false)
}

function of_context() -> ai.Context {
    own return_type = OfOptionResult.type()
    ai.Context {
        client: ai.ContextClient {
            name: "test",
            provider: "openai",
            default_role: "user",
            allowed_roles: ["user"],
        },
        tags: {},
        _output_format: ai.internal.build_output_format(return_type),
    }
}

function of_render_hoist_classes(
    hoist_classes: bool | "auto" | string[],
) -> string {
    own ctx = of_context()
    ctx.output_format(prefix = null, hoist_classes = hoist_classes)
}

test "output format preserves legacy hoist classes shapes" {
    own all = of_render_hoist_classes(true)
    own disabled = of_render_hoist_classes(false)
    own automatic = of_render_hoist_classes("auto")
    own subset = of_render_hoist_classes(["output_format_options.OfOptionChild"])

    assert.contains(all, "output_format_options.OfOptionChild {")
    assert.contains(all, "output_format_options.OfOptionResult {")
    assert.is_true(disabled.includes("output_format_options.OfOptionChild {") == false)
    assert.equal(disabled, automatic)
    assert.contains(subset, "output_format_options.OfOptionChild {")
    assert.is_true(subset.includes("output_format_options.OfOptionResult {") == false)
}

test "output format distinguishes omitted options from explicit null" {
    own defaults = of_context().output_format(always_hoist_enums = true)
    own without_prefixes = of_context().output_format(
        prefix = null,
        enum_value_prefix = null,
        always_hoist_enums = true,
    )

    assert.contains(defaults, "Answer in JSON")
    assert.contains(defaults, "\n- First")
    assert.is_true(without_prefixes.includes("Answer in JSON") == false)
    assert.contains(without_prefixes, "\nFirst")
    assert.is_true(without_prefixes.includes("\n- First") == false)
}

test "output format renders explicit defaults as omitted ones" {
    own defaults = of_context().output_format()
    assert.equal(of_context().output_format(map_style = "object"), defaults)
    assert.equal(of_context().output_format(render_null_as = null), defaults)
    assert.equal(of_context().output_format(quote_class_fields = false), defaults)
    assert.equal(of_context().output_format(hoist_classes = "auto"), defaults)
}
