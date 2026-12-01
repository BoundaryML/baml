// A callback parameter with no `throws` clause gives its function an implicit
// effect parameter `E` (TYPE_SYSTEM.md, Functions rule 4). `E` is realized per
// call like any generic: a value whose type mentions it carries the solved
// effect at runtime, never an erased `throws unknown`.

function never_cb() -> int throws never { 1 }

function string_cb() -> int throws string { throw "boom" }

function wrap(arg: () -> int) -> unknown { [arg] }

function capture(arg: () -> int) -> unknown { () -> int { arg() } }

function wrap_generic<T>(seed: T, arg: () -> T) -> unknown { [arg] }

function wrap_optional(arg: (() -> int)? = null) -> unknown { [arg] }

test "callback_effect_realized_in_list" {
    assert.equal(
        reflect.Type.of_value(wrap(never_cb)),
        reflect.Type.of<(() -> int throws never)[]>(),
    )
}

test "callback_effect_realized_in_capturing_lambda" {
    assert.equal(
        reflect.Type.of_value(capture(never_cb)),
        reflect.Type.of<(() -> int throws never)>(),
    )
}

test "callback_effect_realized_as_thrown_type" {
    assert.equal(
        reflect.Type.of_value(wrap(string_cb)),
        reflect.Type.of<(() -> int throws string)[]>(),
    )
}

test "callback_effect_realized_under_turbofish" {
    assert.equal(
        reflect.Type.of_value(wrap_generic<int>(1, never_cb)),
        reflect.Type.of<(() -> int throws never)[]>(),
    )
}

test "callback_effect_realized_through_function_value" {
    let f: (() -> int throws never) -> unknown throws never = wrap;
    assert.equal(
        reflect.Type.of_value(f(never_cb)),
        reflect.Type.of<(() -> int throws never)[]>(),
    )
}

test "omitted_optional_callback_effect_is_never" {
    assert.equal(
        reflect.Type.of_value(wrap_optional()),
        reflect.Type.of<((() -> int throws never)?)[]>(),
    )
}

// Generics are invariant, so an erased `throws unknown` element type would
// make this arm miss.
test "callback_effect_list_matches_its_static_type" {
    let matched = match (wrap(never_cb)) {
        let _xs: (() -> int throws never)[] => true,
        _ => false,
    };
    assert.is_true(matched)
}

test "realized_callback_effect_is_catchable" {
    let caught = match (wrap(string_cb)) {
        let xs: (() -> int throws string)[] => {
            let r = { xs[0]() } catch (e) { let _s: string => -1 };
            r
        },
        _ => 0,
    };
    assert.equal(caught, -1)
}
