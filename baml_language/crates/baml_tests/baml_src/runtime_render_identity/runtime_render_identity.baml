// BEP-066 R-3 executable oracles: one LLM render context cannot assign two
// non-equivalent runtime definitions to the same displayed qualified name,
// and non-regular recursive generics are rejected before the render walk can
// diverge. Ported from the Rust `runtime_render_identity.rs` suite; the one
// host-boundary test (an uncatchable `baml.errors.RenderPrompt` escaping
// `output_format`, which declares `throws never`) remains in Rust.

global IdentityClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function make_identity_client() -> ai.Client {
    openai.ResponsesClient.new(
        model = "gpt-4o-mini",
        api_key = "test-key",
        base_url = "http://localhost:1234",
    )
}

function Render_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Render",
        target_function: Render<T>,
        args: {},
        default_client: make_identity_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function Render<T>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    Render_spec<T>().call(client = own client, on_event = own on_event)
}

function Render_render_prompt<T>() -> ai.Prompt {
    Render_spec<T>().prompt()
}

test "non-equivalent same-name runtime classes fail before render" {
    own left = reflect.Class.new("Collision", { "left": int.type() });
    own right = reflect.Class.new("Collision", { "right": string.type() });
    own combined = reflect.Union.new([left, right]);
    let type Combined = combined;
    assert.equal(
        Render_render_prompt<Combined>().text() catch (e) {
            reflect.errors.CompilationError => {
                `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
            },
            _ => "wrong render error",
        },
        "E0162|type `Collision` has non-equivalent definitions in the same LLM render context",
    )
}

test "recursive and equivalent same-name runtime classes still render" {
    own node = reflect.Class.builder("Node");
    node.field("value", int.type());
    node.field("next", node.type().optional());
    own node_t = node.build();
    let type Node = node_t;
    own recursive_prompt = Render_render_prompt<Node>().text();
    assert.is_true(recursive_prompt.includes("Node"));

    own left = reflect.Class.new("Collision", { "value": int.type() });
    own right = reflect.Class.new("Collision", { "value": int.type() });
    own equivalent = reflect.Union.new([left, right]);
    let type Equivalent = equivalent;
    own equivalent_prompt = Render_render_prompt<Equivalent>().text();
    assert.is_true(equivalent_prompt.includes("value"))
}

class Chain<T> {
    next: Chain<Chain<T>>,
}

test "non-regular recursive generic fails before render" {
    assert.equal(
        Render_render_prompt<Chain<int>>().text() catch (e) {
            reflect.errors.CompilationError => {
                `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
            },
            _ => "wrong render error",
        },
        "E0162|non-regular recursive generic class `runtime_render_identity.Chain` expands from `runtime_render_identity.Chain<int>` to `runtime_render_identity.Chain<runtime_render_identity.Chain<int>>` and cannot be rendered as an LLM output schema",
    )
}

interface Wrapped<T> {
    value: T,
}

class ChainWrapped<T> {
    next: ChainWrapped<Wrapped<T>>,
}

// The bounded specialization analysis must run BEFORE the structural
// interface walk, which keys every realization and would diverge here.
test "interface-wrapped recursive generic fails before interface walk" {
    assert.equal(
        Render_render_prompt<ChainWrapped<int>>().text() catch (e) {
            reflect.errors.CompilationError => {
                `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
            },
        },
        "E0162|non-regular recursive generic class `runtime_render_identity.ChainWrapped` expands from `runtime_render_identity.ChainWrapped<int>` to `runtime_render_identity.ChainWrapped<runtime_render_identity.Wrapped<int>>` and cannot be rendered as an LLM output schema",
    )
}

@sap.Alias(name = "Container")
class Box<T> {
    value: T,
}

@sap.Alias(name = "Container")
class Crate<T> {
    value: T,
}

class Both {
    boxed: Box<int>,
    crated: Crate<int>,
}

test "colliding non-hoisted generic aliases render inline" {
    own rendered = Render_render_prompt<Both>().text();
    assert.is_true(rendered.includes("boxed:"));
    assert.is_true(rendered.includes("crated:"));
    assert.is_true(!rendered.includes("Container<int>"))
}

class Step<A, B> {
    next: Step<B[], int>?,
}

test "finite transformed recursion reaches an exact cycle" {
    own rendered = Render_render_prompt<Step<string, bool>>().text();
    assert.is_true(rendered.includes("Step<int[], int>"))
}

interface OpenValue {
    value: string,
}

class BoxPlain<T> {
    value: T,
}

class Envelope {
    concrete: BoxPlain<int>,
    open: BoxPlain<OpenValue>,
}

test "open interface in second generic specialization is rejected" {
    assert.equal(
        Render_render_prompt<Envelope>().text() catch (e) {
            reflect.errors.CompilationError => {
                `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
            },
        },
        "E0161|field `runtime_render_identity.Envelope.open.value` has open interface type `runtime_render_identity.OpenValue`, which cannot be rendered as an LLM output schema",
    )
}

@sap.Alias(name = "Sleeve")
class BoxRec<T> {
    value: T,
    next: BoxRec<T>?,
}

function RenderPair_spec<T, U>() -> ai.FunctionSpec<BoxRec<T> | BoxRec<U>> {
    ai.FunctionSpec<BoxRec<T> | BoxRec<U>> {
        spec_name: "RenderPair",
        target_function: RenderPair<T, U>,
        args: {},
        default_client: make_identity_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function RenderPair<T, U>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> BoxRec<T> | BoxRec<U> {
    RenderPair_spec<T, U>().call(client = own client, on_event = own on_event)
}

function RenderPair_render_prompt<T, U>() -> ai.Prompt {
    RenderPair_spec<T, U>().prompt()
}

test "runtime type arguments with the same display name remain distinct" {
    own left = reflect.Class.new("Arg", { "value": int.type() });
    own right = reflect.Class.new("Arg", { "value": int.type() });
    let type Left = left;
    let type Right = right;
    assert.equal(
        RenderPair_render_prompt<Left, Right>().text() catch (e) {
            reflect.errors.CompilationError => {
                `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
            },
        },
        "E0162|classes `runtime_render_identity.BoxRec<Arg>` and `runtime_render_identity.BoxRec<Arg>` both render as `Sleeve<Arg>` in the same LLM render context",
    )
}
