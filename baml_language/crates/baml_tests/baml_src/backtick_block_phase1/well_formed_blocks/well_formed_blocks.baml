function G_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "G",
        target_function: G,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${for (borrow x in [1, 2])}${x}${endfor}${if (true)}a${else if (false)}b${else}c${endif}`,
    }
}

function G(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    G_spec().call(client = own client, on_event = own on_event)
}

test "well_formed_blocks_have_no_structural_diagnostic" {
    // Reaching the test means the complete for/if block structure compiled.
    assert.equal(1, 1)
}
