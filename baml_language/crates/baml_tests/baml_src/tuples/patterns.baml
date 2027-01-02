
function tpp_annotated_scrutinee(a: int, b: string?) -> string {
    match ((a, b): (int, string?)) {
        (0, borrow _s: null) => "zero",
        (borrow n, null) => `${n}`,
        (_, borrow s: string) => s,
    }
}

test "tuple_match_annotated_scrutinee" {
    assert.equal(tpp_annotated_scrutinee(0, null), "zero")
    assert.equal(tpp_annotated_scrutinee(3, null), "3")
    assert.equal(tpp_annotated_scrutinee(3, "s"), "s")
}

function tpp_if_let(pair: (int, string)?) -> string {
    if own (own n, own s) = pair {
        `${s}${n}`
    } else {
        "none"
    }
}

function tpp_if_let_refutable(pair: (int, string)) -> string {
    if own (0, own s) = pair {
        s
    } else {
        "nonzero"
    }
}

function tpp_if_const(pair: (int, int)?) -> int {
    if borrow (borrow a, borrow b) = pair {
        a + b
    } else {
        -1
    }
}

test "tuple_if_let" {
    assert.equal(tpp_if_let((1, "a")), "a1")
    assert.equal(tpp_if_let(null), "none")
    assert.equal(tpp_if_let_refutable((0, "zero")), "zero")
    assert.equal(tpp_if_let_refutable((1, "one")), "nonzero")
    assert.equal(tpp_if_const((2, 3)), 5)
    assert.equal(tpp_if_const(null), -1)
}

class TppBox {
    mut v: int?,
}

function tpp_clear(mut b: TppBox) -> bool {
    b.v = null;
    true
}

function tpp_class_bind_from_tested(own b: TppBox) -> int? {
    match (b) {
        TppBox { v: borrow n: int } if (tpp_clear(mut b)) => n,
        _ => -1,
    }
}

test "pattern_binds_the_tested_value" {
    assert.equal(tpp_class_bind_from_tested(TppBox { v: 7 }), 7)
}

function tpp_unknown_shape(v: unknown) -> string {
    match (v) {
        (borrow a: int, borrow b: string) => `${b}${a}`,
        (borrow a, borrow b) => "pair",
        (borrow a,) => "single",
        _ => "other",
    }
}

test "tuple_shape_test_ignores_carried_slot_types" {
    assert.equal(tpp_unknown_shape((1, "a")), "a1")
    assert.equal(tpp_unknown_shape(("a", 1)), "pair")
    assert.equal(tpp_unknown_shape((true,)), "single")
    assert.equal(tpp_unknown_shape([1, 2]), "other")
    assert.equal(tpp_unknown_shape(3), "other")
}

function tpp_takes_int_row(t: (int, bool)) -> int {
    if (t.1) { t.0 } else { -t.0 }
}

function tpp_arm_elimination(t: (int, bool) | (string, bool)) -> int {
    match (t) {
        (borrow n: int, _) => tpp_takes_int_row(t),
        (borrow s: string, _) => s.length(),
    }
}

function tpp_carried_arm(t: (int?, bool) | (int, bool)) -> string {
    match (t) {
        borrow r: (int, bool) => "narrow",
        borrow r: (int?, bool) => "wide",
    }
}

function tpp_wide_row() -> (int?, bool) {
    (1, true)
}

test "tuple_arm_selection" {
    assert.equal(tpp_arm_elimination((2, false)), -2)
    assert.equal(tpp_arm_elimination(("abc", true)), 3)
    assert.equal(tpp_carried_arm((1, true)), "narrow")
    assert.equal(tpp_carried_arm(tpp_wide_row()), "wide")
}

function tpp_generic_shape<T>(value: T) -> string {
    match (value) {
        (borrow a: int, borrow b: string) => `${b}${a}`,
        (borrow a, borrow b) => "pair",
        (borrow a,) => "single",
        _ => "other",
    }
}

function tpp_generic_union<T>(value: T | (int, bool)) -> string {
    match (value) {
        (borrow a: int, _) => `${a + 1}`,
        (borrow a: string, _) => a,
        _ => "other",
    }
}

function tpp_generic_optional<T>(value: T?) -> string {
    match (value) {
        (borrow a, borrow b) => "pair",
        null => "null",
        _ => "other",
    }
}

function tpp_generic_nested<T>(value: (T, string)) -> string {
    match (value) {
        ((borrow a: int, _), _) => `${a + 1}`,
        ((borrow a: string, _), _) => a,
        _ => "other",
    }
}

function tpp_interface_shape(value: baml.ToString) -> string {
    match (value) {
        (borrow a: int, _) => `${a + 1}`,
        _ => "other",
    }
}

function tpp_type_before_value_shape(value: unknown) -> int {
    match (value) {
        (int, unknown) => 1,
        (borrow n: int, _) => 2,
        _ => 3,
    }
}

test "tuple_shape_patterns_preserve_open_generic_alternatives" {
    assert.equal(tpp_generic_shape((1, "a")), "a1")
    assert.equal(tpp_generic_shape(("a", 1)), "pair")
    assert.equal(tpp_generic_shape((true,)), "single")
    assert.equal(tpp_generic_shape([1, 2]), "other")
    assert.equal(tpp_generic_shape(1), "other")
    assert.equal(tpp_generic_union<(string, bool)>(("a", true)), "a")
    assert.equal(tpp_generic_union<string>((1, true)), "2")
    assert.equal(tpp_generic_union<string>("a"), "other")
    assert.equal(tpp_generic_union<(string,)>(("a",)), "other")
    assert.equal(tpp_generic_optional<(int, bool)>((1, true)), "pair")
    assert.equal(tpp_generic_optional<string>(null), "null")
    assert.equal(tpp_generic_optional<string>("a"), "other")
    assert.equal(tpp_generic_nested(((1, true), "a")), "2")
    assert.equal(tpp_generic_nested((("a", true), "a")), "a")
    assert.equal(tpp_generic_nested((1, "a")), "other")
    assert.equal(tpp_interface_shape((1, true)), "2")
    assert.equal(tpp_interface_shape([1, 2]), "other")
    assert.equal(tpp_type_before_value_shape((1, true)), 2)
    own carried: (int, unknown) = (1, true);
    assert.equal(tpp_type_before_value_shape(carried), 1)
}
