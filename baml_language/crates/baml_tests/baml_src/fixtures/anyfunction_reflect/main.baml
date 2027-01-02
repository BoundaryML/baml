// BEP-062 AnyFunction slice, positive cases: derived conformance for every
// arrow shape, covariant pins, existential widening, reflect.signature member
// access, and call_any's
// R/E-from-pins typing with an exhaustive wildcard-free catch.

class ToolError {
    message: string
}

class Doc {
    title: string
}

function web_search(q: string) -> Doc[] throws ToolError {
    if q == "boom" {
        throw ToolError { message: "no results" }
    }
    return [Doc { title: q }]
}

function current_time() -> string throws never {
    return "now"
}

function bare_and_pinned() -> int throws never {
    own f: reflect.AnyFunction = web_search
    own g: reflect.AnyFunction<Returns = Doc[] | string, Throws = ToolError> = web_search
    // Covariant pins: a narrower existential fits a wider one, and every
    // existential fits the bare (unknown-pinned) form.
    borrow widened: reflect.AnyFunction<Returns = Doc[] | string | int, Throws = ToolError> = g
    borrow bare: reflect.AnyFunction = g
    return 0
}

function heterogeneous_tool_map() -> map<string, reflect.AnyFunction<Returns = Doc[] | string, Throws = ToolError>> throws never {
    // Each function coerces independently: Doc[] and string both fit the
    // Returns pin; never and ToolError both fit the Throws pin.
    return {
        "search": web_search,
        "now": current_time,
    }
}

function signature_access(f: reflect.AnyFunction) -> string throws never {
    own sig = reflect.signature(f)
    // The error channel field is `errors` (no keyword-named fields),
    // and `type` is an ordinary member name on `reflect.Arg`.
    own parts = sig.returns.to_string() + sig.errors.to_string() + sig.args.length().to_string()
    for (borrow arg in sig.args) {
        parts = parts + arg.name + arg.type.to_string()
    }
    for (own key in sig.opts.keys()) {
        borrow opt = sig.opts.get(key)
        if opt != null {
            parts = parts + key + opt.type.to_string()
        }
    }
    return parts
}

function typed_dispatch(name: string, own args: map<string, unknown>) -> Doc[] | string throws never {
    own tools = heterogeneous_tool_map()
    borrow f = tools.get(name)
    if f is null {
        return "no-such-tool"
    }
    // R and E come from the pins: the channel is exactly
    // ToolError | reflect.InvalidArgumentError | reflect.errors.CompilationError,
    // so this catch is exhaustive with no wildcard arm.
    return match (f) {
        borrow sf: reflect.SharedFunction<Returns = Doc[] | string, Throws = ToolError> => sf.call_dynamic(own args) catch (e) {
            ToolError => "tool-error:" + e.message,
            reflect.InvalidArgumentError => "bad-args",
            reflect.errors.CompilationError => "uncompiled-generic"
        },
        _ => "not-shared"
    }
}

// A runtime enum, bound as a scoped type, is a legal type argument for the
// parsing and prompt helpers of a spec. This compile model pins the public surface while the
// executable scenarios in `reflect_call_any.rs` prove rendering and SAP landing.
global RuntimeEnumClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
);

function RuntimeClassify_spec<T>(input: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "RuntimeClassify",
        target_function: RuntimeClassify<T>,
        args: { "input": input },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Choose a category for ${input}.\n${ctx.output_format()}`,
    }
}

function RuntimeClassify<T>(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    RuntimeClassify_spec<T>(input = input).call(client = own client, on_event = own on_event)
}

function RuntimeClassify_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function RuntimeClassify_render_prompt<T>(input: string) -> ai.Prompt {
    RuntimeClassify_spec<T>(input = input).prompt()
}

function runtime_enum_spec_helpers_compile() -> string {
    own category = reflect.Enum.new("Category", [
        reflect.Enum.value("RED"),
        "BLUE",
    ])
    let type Category = category;
    own prompt = RuntimeClassify_render_prompt<Category>("sample").text()
    own parsed = RuntimeClassify_parse<Category>(`"RED"`)
    return prompt + reflect.Enum.get_value(parsed)
}
