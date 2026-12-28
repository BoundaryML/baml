//! Prompt builders for the specs these tests write by hand. A spec is an
//! ordinary `ai.FunctionSpec` value; these fill its `prompt_template`.

/// A spec's `prompt_template` from a backtick template with `ctx`, `role` and
/// `cache` in scope: `prompt_template: root.spec_support.prompt_template` + the template.
//baml:tagged_string
function prompt_template(
    body: (
        role: (name: string, metadata?: map<string, json>) -> ai.Role throws never,
        cache: (args?: json) -> ai.CacheDelimiter throws never,
        ctx: ai.internal.SpecCtx,
    ) -> baml.TaggedString,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    let render = (output_format: ai.OutputFormat) -> {
        let ctx = ai.internal.SpecCtx { _output_format: output_format };
        let tagged = body(ai.internal.make_role, ai.internal.make_cache, ctx) catch_all (e) {
            _ => {
                throw ai.errors.PromptRenderError {
                    message: "prompt template rendering threw",
                    cause: e,
                };
            },
        };
        ai.internal.assemble_llm_prompt(tagged.parts, tagged.values)
    };
    render
}

/// A spec's `prompt_template` that is one fixed text.
function prompt_text(
    text: string,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (_: ai.OutputFormat) -> {
        ai.internal.assemble_llm_prompt([text], [])
    }
}
