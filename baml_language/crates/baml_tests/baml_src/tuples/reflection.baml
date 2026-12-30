

test "tuple_new_builds_slots_in_order" {
    let pair = reflect.Tuple.new([int.type(), string.type()]);
    assert.is_true(pair.as_type() == reflect.Type.of<(int, string)>());
    assert.is_true(pair.as_type() != reflect.Type.of<(string, int)>());
    assert.equal(pair.element_types().length(), 2);
    assert.is_true(pair.element_types()[1] == string.type())
}

test "tuple_new_singleton_stays_a_tuple" {
    let single = reflect.Tuple.new([int.type()]);
    assert.is_true(single.as_type() == reflect.Type.of<(int,)>());
    assert.is_true(single.as_type() != int.type())
}

test "tuple_new_nests_and_accepts_views" {
    let inner = reflect.Tuple.new([int.type()]);
    let outer = reflect.Tuple.new([inner, reflect.Union.new([string.type(), int.type()])]);
    assert.is_true(outer.as_type() == reflect.Type.of<((int,), string | int)>())
}

test "tuple_new_accepts_an_empty_list" {
    let empty = reflect.Tuple.new([]);
    assert.equal(empty.element_types().length(), 0);
    assert.is_true(empty.as_type() == reflect.Tuple.new([]).as_type())
}

test "a_tuple_of_nothing_is_the_unit_type" {
    let empty = reflect.Tuple.new([]).as_type();
    assert.is_true(empty == reflect.Type.of<()>());
    assert.is_true(empty == reflect.Type.of<null>());
    assert.is_true(empty.as_tuple() == null);
    assert.is_true(empty != reflect.Type.of<(null,)>())
}


function tr_view_string() -> string {
    let view: reflect.Tuple = reflect.Type.of<(int, string)>().as_tuple() else {
        return "not a tuple view";
    };
    view.to_string()
}

test "tuple_view_to_string_renders_the_wrapped_type" {
    assert.equal(tr_view_string(), "(int, string)");
    assert.equal(reflect.Tuple.new([int.type()]).to_string(), "(int,)");
    assert.equal(reflect.Tuple.new([]).to_string(), "null");
    assert.equal(string.from(reflect.Tuple.new([int.type()])), "(int,)")
}

test "tuple_to_baml_spells_slots_in_order" {
    assert.equal(
        reflect.Tuple.new([int.type(), string.type().optional()]).to_baml(),
        "type RuntimeType = (int, string?)",
    );
    assert.equal(reflect.Tuple.new([int.type()]).to_baml(), "type RuntimeType = (int,)");
    assert.equal(
        reflect.Tuple.new([reflect.Union.new([int.type(), string.type()])]).array().to_baml(),
        "type RuntimeType = (int | string,)[]",
    )
}

test "tuple_to_baml_spells_nested_runtime_classes" {
    let point = reflect.Class.new("TrPoint", { "x": int.type() });
    let source = reflect.Tuple.new([point, reflect.Tuple.new([point.optional()])]).to_baml();
    assert.equal(source, "class TrPoint {\n  x: int\n}\n\ntype RuntimeType = (TrPoint, (TrPoint?,))")
}

test "tuple_kind_matches_the_tuple_arm" {
    let arity = match (reflect.Tuple.new([int.type(), bool.type(), string.type()]).kind()) {
        let tuple: reflect.Tuple => tuple.element_types().length(),
        _ => -1,
    };
    assert.equal(arity, 3)
}


function tr_instantiated_pair() -> (int, string) {
    reflect.Tuple.instantiate<(int, string)>([1, "a"])
}

test "tuple_instantiate_builds_a_value" {
    assert.is_true(tr_instantiated_pair() == (1, "a"));
    assert.is_true(
        reflect.Type.of_value(tr_instantiated_pair()) == reflect.Type.of<(int, string)>(),
    )
}

function tr_instantiated_wide() -> (string | int,) {
    reflect.Tuple.instantiate<(string | int,)>(["x"])
}

test "tuple_instantiate_carries_the_slot_types" {
    assert.is_true(
        reflect.Type.of_value(tr_instantiated_wide()) == reflect.Type.of<(string | int,)>(),
    )
}

function tr_unit_type() -> reflect.Type {
    reflect.Tuple.new([]).as_type()
}

function tr_unit_rendered() -> string {
    let type Unit = tr_unit_type();
    string.from(reflect.Tuple.instantiate<Unit>([]))
}

function tr_unit_reflected() -> bool {
    let type Unit = tr_unit_type();
    let unit = reflect.Tuple.instantiate<Unit>([]);
    reflect.Type.of_value(unit) == tr_unit_type() && unit == reflect.Tuple.instantiate<Unit>([])
}

function tr_unit_instantiated() -> () {
    reflect.Tuple.instantiate<()>([])
}

test "tuple_instantiate_of_no_slots_is_the_unit_value" {
    assert.is_true(tr_unit_instantiated() == ());
    assert.equal(tr_unit_rendered(), "null");
    assert.is_true(tr_unit_reflected())
}

function tr_instantiate_error(values: unknown[]) -> string {
    reflect.Tuple.instantiate<(int, string)>(values) catch (e) {
        reflect.errors.InvalidArgument { message } => {
            return message;
        }
    };
    "no error"
}

function tr_instantiate_non_tuple() -> string {
    reflect.Tuple.instantiate<int[]>([1]) catch (e) {
        reflect.errors.InvalidArgument { message } => {
            return message;
        }
    };
    "no error"
}

function tr_instantiate_nested(inner: (int,)) -> string {
    reflect.Tuple.instantiate<((int?,),)>([inner]) catch (e) {
        reflect.errors.InvalidArgument { message } => {
            return message;
        }
    };
    "no error"
}

function tr_instantiate_nested_exact() -> bool {
    let inner: (int?,) = (1,);
    reflect.Tuple.instantiate<((int?,),)>([inner]) == ((1,),)
}

test "tuple_instantiate_rejects_bad_values" {
    assert.equal(
        tr_instantiate_nested((1,)),
        "reflect.Tuple.instantiate: slot 0 of `((int | null,),)` expects `(int | null,)`, got `(int,)`: a tuple keeps the slot types it was built with; build it as `(int | null,)` first",
    );
    assert.is_true(tr_instantiate_nested_exact());
    assert.equal(
        tr_instantiate_error([1]),
        "reflect.Tuple.instantiate: `(int, string)` has 2 slots, got 1 values",
    );
    assert.equal(
        tr_instantiate_error([1, 2]),
        "reflect.Tuple.instantiate: slot 1 of `(int, string)` expects `string`, got `int`",
    );
    assert.equal(
        tr_instantiate_non_tuple(),
        "reflect.Tuple.instantiate expects a tuple type, got `int[]`",
    )
}

function tr_holds_types() -> bool {
    let held = (int.type(), (reflect.Tuple.new([]).as_type(),));
    reflect.Type.of_value(held) == reflect.Type.of<(reflect.Type, (reflect.Type,))>()
        && held.1.0 == reflect.Tuple.new([]).as_type()
}

function tr_cyclic() -> bool {
    let items: unknown[] = [];
    let wrapped = (items, 1);
    items.push(wrapped);
    reflect.Type.of_value(wrapped) == reflect.Type.of<(unknown[], int)>()
}

test "tuple_value_reflection_does_not_walk_slots" {
    assert.is_true(tr_holds_types());
    assert.is_true(tr_cyclic())
}


interface TrPair<T> {
    pair: (T, int),
}

interface TrNestedPair<T> {
    pair: ((T,), T[]),
}

test "witness_substitutes_type_parameters_inside_tuple_fields" {
    let witness = reflect.Interface.implementation<TrPair<string>>().field("pair");
    let holder = reflect.Class.new(
        "TrPairHolder",
        { "pair": reflect.Tuple.new([string.type(), int.type()]) },
        implementations = [witness],
    );
    assert.is_true(holder.implements(reflect.Type.of<TrPair<string>>()));

    let nested = reflect.Interface.implementation<TrNestedPair<int>>().field("pair");
    let nested_holder = reflect.Class.new(
        "TrNestedHolder",
        { "pair": reflect.Type.of<((int,), int[])>() },
        implementations = [nested],
    );
    assert.is_true(nested_holder.implements(reflect.Type.of<TrNestedPair<int>>()))
}

test "witness_rejects_a_mismatched_tuple_field" {
    let witness = reflect.Interface.implementation<TrPair<string>>().field("pair");
    let result = reflect.Class.new(
        "TrPairMismatch",
        { "pair": reflect.Tuple.new([int.type(), int.type()]) },
        implementations = [witness],
    ) catch (e) {
        reflect.errors.CompilationError => {
            null
        }
    };
    assert.is_true(result == null)
}


const TrClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function TrRender_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "TrRender",
        target_function: TrRender<T>,
        args: {},
        default_client: ai.clients.resolve(TrClient),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function TrRender<T>(client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> T {
    TrRender_spec<T>().call(client = client, on_event = on_event)
}

function TrRender_render_prompt<T>() -> ai.Prompt {
    TrRender_spec<T>().prompt()
}

test "non_equivalent_same_name_classes_in_tuple_slots_fail_before_render" {
    let left = reflect.Class.new("TrCollision", { "left": int.type() });
    let right = reflect.Class.new("TrCollision", { "right": string.type() });
    let type Combined = reflect.Tuple.new([left, reflect.Tuple.new([right])]);
    assert.equal(
        TrRender_render_prompt<Combined>().text() catch (e) {
            reflect.errors.CompilationError => {
                `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
            },
            _ => "wrong render error",
        },
        "E0162|type `TrCollision` has non-equivalent definitions in the same LLM render context",
    )
}

test "equivalent_same_name_classes_behind_tuple_fields_still_render" {
    let left_inner = reflect.Class.new("TrInner", { "value": int.type() });
    let right_inner = reflect.Class.new("TrInner", { "value": int.type() });
    let left = reflect.Class.new("TrOuter", { "pair": reflect.Tuple.new([left_inner, int.type()]) });
    let right = reflect.Class.new("TrOuter", { "pair": reflect.Tuple.new([right_inner, int.type()]) });
    let type Both = reflect.Union.new([left, right]);
    let rendered = TrRender_render_prompt<Both>().text() catch (e) {
        reflect.errors.CompilationError => {
            `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
        },
        _ => "wrong render error",
    };
    assert.is_true(rendered.includes("pair"));
    assert.is_true(!rendered.includes("E0162"))
}

interface TrOpen {
    value: string,
}

test "open_interface_in_a_tuple_slot_is_rejected" {
    let holder = reflect.Class.new(
        "TrOpenHolder",
        { "pair": reflect.Tuple.new([int.type(), reflect.Tuple.new([reflect.Type.of<TrOpen>()])]) },
    );
    let type Holder = holder;
    let rendered = TrRender_render_prompt<Holder>().text() catch (e) {
        reflect.errors.CompilationError => {
            `${e.diagnostics[0].code}|${e.diagnostics[0].message}`
        },
        _ => "wrong render error",
    };
    assert.is_true(
        rendered.starts_with("E0161|field `TrOpenHolder.pair` has open interface type `"),
    );
    assert.is_true(rendered.includes("TrOpen`, which cannot be rendered"))
}

function tr_get_error(value: unknown, index: int) -> string {
    reflect.Tuple.get_element(value, index) catch (e) {
        reflect.errors.InvalidArgument { message } => { return message; }
    };
    "no error"
}

test "tuple_reflection_reads_runtime_selected_slots" {
    let index = 1;
    assert.equal(reflect.Tuple.get_element((1, "a"), index), "a")
    assert.equal(reflect.Tuple.get_element((1, "a"), 0), 1)
    assert.equal(tr_get_error((1, "a"), -1), "reflect.Tuple.get_element: slot -1 is out of range for a tuple of 2 slots")
    assert.equal(tr_get_error((1, "a"), 2), "reflect.Tuple.get_element: slot 2 is out of range for a tuple of 2 slots")
    assert.equal(tr_get_error([1, 2], 0), "reflect.Tuple.get_element expects a tuple value")
    let child = [1];
    let tuple = (child, "a");
    let held = reflect.Tuple.get_element(tuple, 0);
    if let items: int[] = held { items.push(2); }
    assert.equal(tuple.0, [1, 2])
}
