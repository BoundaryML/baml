
function tpe_int() -> int {
    1
}

function tpe_str() -> string {
    "s"
}

function tpe_carried_calls() -> (int, string) {
    (tpe_int(), tpe_str())
}

function tpe_carried_prefix() -> (int, int) {
    (tpe_int(), 2)
}

function tpe_slot_sum(t: (int, string, int)) -> int {
    own (own a, _, own b) = t;
    a + b
}

function tpe_union_slot_sum(t: (int, bool) | (int, string, float)) -> int {
    match (t) {
        (borrow a, _) => a + 1,
        (borrow a, _, _) => a + 2,
    }
}

function tpe_union_slot_mixed(t: (int, bool) | (float, bool)) -> string {
    match t {
        own ints: (int, bool) => "int",
        own floats: (float, bool) => "float",
    }
}

test "tuple_emit_shapes" {
    assert.equal(tpe_carried_calls(), (1, "s"))
    assert.equal(tpe_carried_prefix(), (1, 2))
    assert.equal(tpe_slot_sum((1, "x", 2)), 3)
    assert.equal(tpe_union_slot_sum((1, true)), 2)
    assert.equal(tpe_union_slot_sum((1, "x", 2.5)), 3)
    assert.equal(tpe_union_slot_mixed((1, true)), "int")
    assert.equal(tpe_union_slot_mixed((1.5, true)), "float")
}
