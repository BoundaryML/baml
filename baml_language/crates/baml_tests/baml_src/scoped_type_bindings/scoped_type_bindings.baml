// Scoped runtime type bindings: `let type T = t;` is the one position
// that lifts a runtime type into a type, and `T` is a rigid parameter of the
// frame for the rest of its block. These tests pin that the bound name works
// in every type position, and that the programs it produces run.

class Holder<T> { label: string }

class Wrapper<T> { inner: T }

function wrap<T>(own v: T) -> Wrapper<T> throws never { Wrapper<T> { inner: v } }

function ident<T>(own v: T) -> T throws never { v }

// A value of a rigid `T` comes from an explicit `match` downcast, never from
// a literal.
function as_t<T>(own v: unknown) -> T throws string {
    match (own v) {
        own x: T => x,
        _ => throw "not a T",
    }
}

test "the bound name works in every position the inline spelling had" {
    own t = int.type()
    let type Out = t;
    own literal = Holder<Out> { label: "h" }
    own wrapped = wrap<Out>(as_t<Out>(1))
    assert.equal(literal.label, "h")
    assert.is_true(reflect.Type.of_value(wrapped.inner) == t)
    assert.is_true(reflect.Type.of<Out>() == t)
}

// `reflect.Type.of<Wrapper<T>>()` over a scoped `T` loads the frame slot the
// binding filled, so it is the same type as the static spelling.
test "type.of over a scoped binding realizes the bound type" {
    own t = string.type()
    let type T = t;
    assert.is_true(reflect.Type.of<Wrapper<T>>() == Wrapper<string>.type())
}

// A type known statically binds through `reflect.Type.of`, realized in the
// enclosing frame; `T` is just as opaque statically.
test "a statically known operand realizes its template" {
    let type T = Wrapper<string>.type();
    assert.is_true(reflect.Type.of<T>() == Wrapper<string>.type())
    assert.is_true(reflect.Type.of<T[]>() == reflect.Type.of<Wrapper<string>[]>())
}

// A scoped `T` in a type pattern is a membership test against the bound type,
// through the ordinary `is`/`match` road.
test "a scoped binding in a pattern tests membership against the bound type" {
    own t = string.type()
    let type T = t;
    own value: unknown = Wrapper<string> { inner: "ok" }
    own text: unknown = "plain"
    assert.is_true(value is Wrapper<T>)
    assert.is_true(!(text is Wrapper<T>))
    assert.is_true(text is T)
    assert.is_true(match (value) {
        Wrapper<T> => true,
        _ => false,
    })
}

class Source {
    function pick<T>(self, own v: T) -> T throws never { v }
}

// Every construct that transports a call's result, on one scoped runtime
// type, asking each value what class it actually carries: the tag rides on
// the value, so all five agree.
function transports() -> string {
    own t = string.type()
    let type T = t;
    own src = Source {}
    own direct = ident<T>(as_t<T>("a"))
    own awaited = scope { await spawn { ident<T>(as_t<T>("b")) } }
    own caught = ident<T>(as_t<T>("c")) catch (e) { _ => 0 }
    own collected = [ident<T>(as_t<T>("d"))]
    own chained = src?.pick<T>(as_t<T>("e"))
    `${reflect.Type.of_value(direct).to_string()} ${reflect.Type.of_value(awaited).to_string()} ${reflect.Type.of_value(caught).to_string()} ${reflect.Type.of_value(collected[0]).to_string()} ${reflect.Type.of_value(chained).to_string()}`
}

test "every transport of a result keeps the runtime type" {
    assert.equal(transports(), "string string string string string")
}

// The error channel: a callee whose `throws` names the parameter compiles and
// runs with a caller that declares no clause of its own.
class Boom<T> { payload: T }

function risky<T>(own v: T, fail: bool) -> int throws Boom<T> {
    if (fail) { throw Boom<T> { payload: v } }
    0
}

// A test body's own `throws` clause is inferred, so a `Boom<Out>` it would
// publish is caught inside the block instead.
test "a scoped runtime type in the error channel runs" {
    own t = string.type()
    let type Out = t;
    own outcome = risky<Out>(as_t<Out>("x"), false) catch (e) {
        Boom<Out> => -1,
        string => -2,
    }
    assert.equal(outcome, 0)
}

// A declared `throws unknown` is the nearest relaxation of a thrown `Boom<T>`
// or `T[]` (their arguments are invariant, so nothing closer than `unknown`
// is free of `T`), so the clause is precise, not extraneous. The thrown value
// keeps its runtime type.
function throws_boom(t: reflect.Type) -> int throws unknown {
    let type T = t;
    risky<T>(as_t<T>("x"), true)
}

function throws_list(t: reflect.Type) -> string throws unknown {
    let type T = t;
    own v: T = as_t<T>(1)
    own a: T[] = [v]
    throw a
}

test "a declared throws unknown covers a scoped thrown type" {
    own string_t = string.type()
    own int_t = int.type()
    own boomed = throws_boom(string_t) catch (e) { _ => e }
    own listed = throws_list(int_t) catch (e) { _ => e }
    assert.is_true(reflect.Type.of_value(boomed) == Boom<string>.type())
    assert.is_true(reflect.Type.of_value(listed) == reflect.Type.of<int[]>())
}

// What leaves a block. A value leaves only through a type that does not
// mention the binding (`-> unknown`, an `unknown` annotation), and a thrown
// type only through a catch inside the block or a clause that names its
// nearest relaxation.
function leaves_as_unknown(t: reflect.Type) -> unknown {
    let type T = t;
    as_t<T>(1)
}

function published_through_an_annotation(t: reflect.Type) -> reflect.Type {
    own boxed: unknown = {
        let type T = t;
        as_t<T>("a")
    }
    reflect.Type.of_value(boxed)
}

function caught_inside(t: reflect.Type) -> int throws never {
    let type T = t;
    risky<T>(as_t<T>("x"), true) catch (e) {
        Boom<T> => 1,
        string => 2,
    }
}

// A binding's narrowing ends with its block: `v` reads as its declared
// `unknown` again afterwards.
function narrowing_ends_with_the_block(t: reflect.Type, v: unknown) -> bool {
    {
        let type T = t;
        if (v is T) {
            borrow narrowed: T = v
            borrow _ = narrowed
        }
    }
    v is string
}

// A `return` from inside the binding's scope leaves through the frame's
// declared return type, exactly as a tail value leaves through its context.
function returns_through_the_declared_type(t: reflect.Type, early: bool) -> unknown {
    let type T = t;
    if (early) { return as_t<T>(1) }
    as_t<T>(2)
}

// An annotated `unknown[]` gives the list literal its element type before
// the block closes, so the `T`-typed element is stored as an `unknown`.
function collected_as_unknown_list(t: reflect.Type) -> unknown[] {
    own vs: unknown[] = {
        let type T = t;
        [ident(as_t<T>(42))]
    }
    vs
}

// A binding's frame slot is keyed by the parameter's identity, never by its
// name, so even the compiler's own effect-parameter spelling is just a name.
function binding_named_like_an_effect_param(t: reflect.Type) -> reflect.Type {
    let type __effect_param_0 = t;
    reflect.Type.of<__effect_param_0>()
}

// An `unknown` is not a type operand: narrow it to `reflect.Type` with
// `match` or `is` first, and the non-type case is handled where it is
// decided, never erased into the frame.
function bind_narrowed(x: unknown) -> string {
    match (x) {
        borrow t: reflect.Type => {
            let type T = t;
            reflect.Type.of<T>().to_string()
        },
        _ => "not a type",
    }
}

test "an operand is narrowed to a type before it binds" {
    own erased: unknown = int.type()
    assert.equal(bind_narrowed(erased), "int")
    assert.equal(bind_narrowed(1), "not a type")
}

// A scoped binding is a frame slot keyed by its own identity. It never
// stands in for a same-named associated type, which is not a slot at all and
// reduces as a `Self.X` projection over the implementor.
interface KeyedStore {
    type Key;
    function probe(self) -> string throws never {
        let type Key = int.type();
        reflect.Type.of<Key>().to_string() + "/" + reflect.Type.of<Self.Key>().to_string()
    }
}

class Shelf {
    implements KeyedStore {
        type Key = string;
    }
}

test "a scoped binding does not shadow a same-named associated type" {
    assert.equal(Shelf {}.probe(), "int/string")
}

// `let _ = { … }` binds nothing, so a `T`-typed value there is discarded
// exactly as a statement's would be.
function discarded_by_a_wildcard(t: reflect.Type) -> int {
    own _ = {
        let type T = t;
        as_t<T>(1)
    }
    2
}

test "values and effects leave a block only through binding-free types" {
    own int_t = int.type()
    own string_t = string.type()
    assert.is_true(reflect.Type.of_value(leaves_as_unknown(int_t)) == int_t)
    assert.is_true(published_through_an_annotation(string_t) == string_t)
    assert.equal(caught_inside(string_t), 1)
    assert.is_true(narrowing_ends_with_the_block(string_t, "s"))
    assert.is_true(reflect.Type.of_value(returns_through_the_declared_type(int_t, true)) == int_t)
    assert.is_true(reflect.Type.of_value(returns_through_the_declared_type(int_t, false)) == int_t)
    own collected = collected_as_unknown_list(int_t)
    assert.is_true(reflect.Type.of_value(collected) == reflect.Type.of<unknown[]>())
    assert.is_true(reflect.Type.of_value(collected[0]) == int_t)
    assert.is_true(binding_named_like_an_effect_param(int_t) == int_t)
    assert.equal(discarded_by_a_wildcard(int_t), 2)
}

// Spec rules that nothing else in the corpus pins. Each behaves as
// `TYPE_SYSTEM.md` says; these keep that from changing silently.
function binding_in_a_parameter_default(
    n: int = { let type D = int.type(); 4 },
) -> int throws never {
    n
}

function the_same_name_bound_twice(t: reflect.Type, u: reflect.Type) -> reflect.Type throws never {
    let type T = t;
    let type T = u;
    reflect.Type.of<T>()
}

// The shape the emit fix exists for: a closure built under one binding is
// called after a sibling block rebound the same frame slot.
function closure_outlives_a_sibling_rebinding(a: reflect.Type, b: reflect.Type) -> reflect.Type throws never {
    own f: () -> reflect.Type throws never = {
        let type T = a;
        () -> { reflect.Type.of<T>() }
    }
    {
        let type U = b;
        own _ = reflect.Type.of<U>()
    }
    f()
}

// A union relaxes its members and simplifies, so `T | int` relaxes to
// `unknown` and a declared `throws unknown` is precise for it.
function throws_a_union_naming_the_binding(t: reflect.Type) -> int throws unknown {
    let type T = t;
    own v: T | int = as_t<T>(1)
    throw v
}

test "spec rules with no other pin" {
    own int_t = int.type()
    own string_t = string.type()
    assert.equal(binding_in_a_parameter_default(), 4)
    assert.is_true(the_same_name_bound_twice(int_t, string_t) == string_t)
    assert.is_true(closure_outlives_a_sibling_rebinding(int_t, string_t) == int_t)
    own thrown = throws_a_union_naming_the_binding(int_t) catch (e) { _ => e }
    assert.is_true(reflect.Type.of_value(thrown) == int_t)
}

// E0097 prints the clause it wants the author to write, so that clause has to
// read back as the type it was built from. The nearest relaxation of a thrown
// `() -> T` is a function type, and a function type only survives a union when
// the union parenthesizes it - this is the printed clause, pasted back.
function advised_clause_applied(t: reflect.Type) -> int throws string | (() -> unknown throws never) {
    let type T extends baml.Clone = t else {
        throw "not clone"
    };
    own v: T = as_t<T>(1)
    throw () -> |own v| { ident<T>(v.clone()) }
}

test "the clause E0097 prints compiles and keeps the thrown value" {
    own thrown = advised_clause_applied(int.type()) catch (e) { _ => e }
    own called = match (thrown) {
        borrow f: () -> unknown throws never => f(),
        _ => null,
    }
    assert.is_true(reflect.Type.of_value(called) == int.type())
}

// A PARTIAL clause (`throws X | _`) is judged by the names it WROTE, exactly
// as a closed clause is: a name that already admits the thrown type publishes
// it, so the binding never reaches the surface and the inferred remainder is
// unaffected. A lambda's own clause is judged the same way; it is pinned in
// the `scoped_type_escape` project instead, because a CALLED lambda carrying
// a partial clause cannot run at all today (see the `BUG` note on the
// lambda's clause judgment in `infer.rs`).
function partial_clause_publishes_a_scoped_throw(t: reflect.Type, plain: bool) -> int throws unknown | _ {
    let type T = t;
    if (plain) { throw "plain" }
    throw Boom<T> { payload: as_t<T>(1) }
}

test "a partial clause publishes a scoped throw through the name it wrote" {
    own int_t = int.type()
    own boomed = partial_clause_publishes_a_scoped_throw(int_t, false) catch (e) { _ => e }
    assert.is_true(reflect.Type.of_value(boomed) == Boom<int>.type())
    // The `_` half still carries what the body infers.
    own plain = partial_clause_publishes_a_scoped_throw(int_t, true) catch (e) { _ => e }
    assert.is_true(reflect.Type.of_value(plain) == string.type())
}

// A runtime type cannot be written in a DECLARATION; the remedy is to bind it
// inside a body and reach the declaration through an ordinary type
// parameter. Pinned so the advice stays followable.
class ParameterizedField<T> { value: Wrapper<T> }

function takes_a_parameterized_field<T>(v: Wrapper<T>) -> reflect.Type throws never {
    reflect.Type.of_value(v.inner)
}

test "a declaration reaches a bound runtime type through a type parameter" {
    own t = int.type()
    let type T = t;
    own site = ParameterizedField<T> { value: Wrapper<T> { inner: as_t<T>(1) } }
    assert.is_true(takes_a_parameterized_field<T>(site.value) == t)
}

// An expectation that is a UNION of function types makes the adapter road
// try each arm speculatively. An arm naming the binding cannot be taken, but
// that refusal belongs to the attempt, not to the program: the `int` arm
// fits, so this compiles and the lambda still works afterwards.
function probed_union_arm_names_the_binding(t: reflect.Type) -> int throws never {
    own f = (a) -> { a }
    {
        let type T = t;
        borrow h: ((a: int) -> int throws never) | ((a: T) -> T throws never) = f
        borrow _ = h
    }
    f(7)
}

test "a speculatively probed arm naming the binding is not an escape" {
    assert.equal(probed_union_arm_names_the_binding(string.type()), 7)
}

// Sibling blocks reuse one frame slot for their bindings. A descriptor
// computed under the first binding keeps that binding wherever it is
// consumed, even after the second block has rebound the slot and even when
// the consumer sits on a later branch.
function sibling_bindings(a: reflect.Type, b: reflect.Type, both: bool) -> reflect.Type[] {
    own first: reflect.Type = {
        let type T = a;
        reflect.Type.of<Wrapper<T>>()
    }
    own second: reflect.Type = {
        let type U = b;
        let type V = reflect.Type.of<Wrapper<U>>();
        reflect.Type.of<V[]>()
    }
    if (both) {
        [first, second]
    } else {
        [second]
    }
}

test "a descriptor keeps its own binding past a sibling rebinding" {
    own int_t = int.type()
    own string_t = string.type()
    own pair = sibling_bindings(int_t, string_t, true)
    assert.is_true(pair[0] == Wrapper<int>.type())
    assert.is_true(pair[1] == reflect.Type.of<Wrapper<string>[]>())
    own single = sibling_bindings(int_t, string_t, false)
    assert.is_true(single[0] == reflect.Type.of<Wrapper<string>[]>())
}

// The Agent scenario: the spec slot takes the bound name, and the program
// dispatches through the inherent `Agent.run<Out>` and parses the reflected
// output type. A scripted `ai.Client` answers with a fixed payload, so the
// loop runs end to end without a network or an API key.
global DefaultClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

class ProbeClient {
    reply: string,

    implements ai.Client {
        function requested_model(self) -> string {
            "probe"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request { method: "POST", url: "https://probe.invalid", headers: {}, body: "{}" }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            ai.ModelTurn {
                child_turns: [],
                calls: [],
                content: [ai.content.Text { text: self.reply }],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }
}

function DynamicOutput_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "DynamicOutput",
        target_function: DynamicOutput<T>,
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

function DynamicOutput<T>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    DynamicOutput_spec<T>().call(client = own client, on_event = own on_event)
}

test "an agent spec takes a scoped runtime type" {
    own output_type = reflect.Class.new("RuntimeOutput", {
        "name": string.type(),
    }).as_type()
    let type Out = output_type;
    own run = ai.Agent.new(
        client = ProbeClient { reply: `{"name":"Pixel"}` },
    ).run(DynamicOutput_spec<Out>())
    assert.equal(reflect.Class.get_field<string>(run.value, "name"), "Pixel")
}

// A written type argument resolves to the parameter the name denotes where
// it is written — the scoped binding inside its block, the function's
// parameter outside — by identity, not by which same-named parameter was
// bound most recently.
function written_args_under_a_shadow<T>(mut log: string[], t: reflect.Type) -> void {
    {
        let type T = t;
        log.push(reflect.Type.of<T>().to_string())
        log.push(reflect.Type.of<T[]>().to_string())
    }
    log.push(reflect.Type.of<T>().to_string())
    log.push(reflect.Type.of<T[]>().to_string());
}

test "a written type argument names the parameter visible where it is written" {
    own log: string[] = []
    written_args_under_a_shadow<string>(mut log, int.type())
    assert.equal(log, ["int", "int[]", "string", "string[]"])
}
